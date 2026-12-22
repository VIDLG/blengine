"""Drive one managed scene in-process, on either platform, from the same phases.

This is the native implementation of `SceneDriver` (see `bleng_scan_runner`). It owns exactly
one thing: running host-owned plans against the App the host already installed, launched and
pinned, and turning the drivers' receipts into the scene's observation trace.

Everything that describes the *scene* lives here — the phase list, the peer hold spec, the
ledgers and the eleven observation derivations — because none of it depends on which platform
invented the steps. A platform subclasses this module's `NativeSceneDriver` and supplies only
the parts that are genuinely about its own executor: what artifact it runs, how it binds the
App, how one phase is launched, and the driver record's kind and scope.

**A scene is a sequence of plans, not one plan.** That is a fact about the firmware, not a
style choice: a notification can only be delivered after the peer's CCC is enabled, so the
host has to act between the App's subscribe and its pull. In this lane the host does not own
the UI loop, so the boundary is a phase boundary: run the subscribe plan, let the host emit,
run the collect plan. Each phase is one run of the platform's driver against the same pinned
process (attach mode is what makes that safe — the App is never relaunched), and the trace is
derived across the phases.

The scene names it can drive are the ones with a phase list here. Adding one is a plan plus a
trace derivation.

Driver record (`driver/record.json`) states what actually ran: the artifact, the phases, the
per-phase receipts and timings. That replaces the Appium session record for this lane, and the
bundle verifier reads it by kind.
"""

from __future__ import annotations

import json
import math
import re
import tempfile
import time
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from pathlib import Path
from traceback import format_exception_only
from typing import Any

from tests.peripherals.nrf52840.nrfix_controller import (
    FAULT_OUTCOME_CODE,
    FaultRequest,
    NrfixGattController,
)
from tools.io.capture import publish_new_json
from tools.rf import action_ledger
from tools.rf.evidence import (
    FAULT_KINDS,
    GATT_VALUE_TEXT,
    SceneEvidence,
    att_status_token,
    render_gatt_value,
)
from tools.rf.plans import (
    CCC_BITS,
    CONTROLS_REQUIRING_LINK,
    DESCRIPTOR_TARGET_KEYS,
    PASSIVE_SILENCE_SECONDS,
    handoff_step,
    plans,
    require_descriptor_target,
)
from tools.rf.receipt import decode_projection, require_plan_receipt
from tools.scenes import receipts

# Standard Bluetooth Core Spec ATT error code used for firmware-injected rejections (Unlikely Error).
REJECT_ATT_RESULT = 0x0E


def _remaining(deadline: float) -> float:
    if type(deadline) not in (int, float) or not math.isfinite(deadline):
        raise ValueError("finite absolute deadline required")
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError("prepared scan deadline exceeded")
    return remaining


@dataclass(frozen=True)
class Phase:
    """One run of the App, and the host action that must precede it.

    `name` is both the record key and the plan's identity (`<scene>.<phase>`, except the
    single-phase scan scene). `host` names an action the host performs between phases; the
    driver performs it under the envelope's own ownership guard, so the fixture is only
    touched while this run still owns the App and the phone.
    """

    name: str
    host: str | None = None


PHASES: dict[str, tuple[Phase, ...]] = {
    "scan": (Phase("scan"),),
    "io": (Phase("io"),),
    "notification": (Phase("subscribe"), Phase("collect", host="publish")),
    "indication": (Phase("subscribe"), Phase("collect", host="publish")),
    # A held read, a queued read cancelled behind it, and the read that completes after the
    # peer releases the hold are separate runs of the App because the *host* has to act
    # between them. The first phase only opens the link: the fixture refuses to hold a read
    # before it has a connected peer, so arming cannot precede the connection.
    "cancellation": (
        Phase("open"),
        Phase("hold", host="hold-arm"),
        Phase("queue", host="hold-verify"),
        Phase("settle", host="hold-release"),
    ),
    # The peer parks the exact write and then refuses it: two host actions (arm, refuse) and
    # three runs of the App — state the value, dispatch the parked write, then observe the
    # refusal and the recovery.
    "write-reject": (
        Phase("open"),
        Phase("dispatch", host="hold-arm"),
        Phase("settle", host="hold-reject"),
    ),
    # The peer parks the subscription's own CCC write and refuses it: one enable, one retry,
    # then the value the host emits is the only proof the recovered lane works.
    "ccc-enable-reject": (
        Phase("open"),
        Phase("enable", host="hold-arm"),
        Phase("settle", host="hold-reject"),
        Phase("collect", host="publish"),
    ),
    # The mirror: the peer refuses the *disable*, so the App must not claim the subscription
    # ended; the host then emits a second value so one probe genuinely decides whether this
    # platform kept delivering, then a real disable ends the lane.
    "ccc-disable-reject": (
        Phase("open"),
        Phase("subscribe"),
        # The host emits between the two: a value can only reach an established subscription.
        Phase("value", host="publish"),
        Phase("hold", host="hold-arm"),
        Phase("reject", host="hold-reject"),
        Phase("probe", host="publish"),
    ),
    # The App's own end of a link it proved it could carry: the host emits once so the
    # subscription is a live lane rather than a stored phase, then the operator's command
    # ends the link and everything the link owned with it.
    "disconnect": (
        Phase("open"),
        Phase("value", host="publish"),
        Phase("sever"),
    ),
    # A connect the peer cannot answer. The host's withdrawal is between the two runs of the
    # App: the scan must have matched first (the App needs an advertisement to address), and
    # the withdrawal must be proved before the attempt, or the attempt measures the peer's
    # presence instead of its absence.
    "connect-failure": (
        Phase("open"),
        Phase("attempt", host="withdraw"),
    ),
    # Cancelling an in-flight connect while the peer is withdrawn, then resuming advertising
    # and proving no ghost initiator hijacks the peer.
    "cancel-connect": (
        Phase("open"),
        Phase("cancel", host="withdraw"),
        Phase("settle", host="resume"),
    ),
    # Facts about the link itself plus post-refresh GATT re-discovery & read-only verification.
    "link-facts": (Phase("facts"),),
    # The peer's descriptor state across a subscription's whole life. One process, no host
    # action: every step is a command the App submits and a reading it publishes.
    "descriptor-io": (Phase("descriptor"),),
    # Unified inventory + adopt + no-scan reconnect: query connected/bonded/companion
    # inventories, adopt key and platform identity, disconnect, let peer resume advertising,
    # then reconnect without scanning.
    "inventory-adopt": (
        Phase("open"),
        Phase("reconnect", host="resume"),
    ),
    # A standing "connect when the peer appears" request. The peer is withdrawn *before* the
    # request, so a link cannot be the plain connect path: it can only appear because the
    # platform was waiting while the peer was gone. The host restores the peer between phases.
    "auto-connect": (
        Phase("open"),
        Phase("arm", host="withdraw"),
        Phase("settle", host="resume"),
    ),
    # The link and its subscription must outlive a background/foreground cycle: the App is
    # sent away, the host emits while it is away, and the value is only observable after it
    # returns. That ordering is the whole claim, so each part is its own phase.
    "background": (
        Phase("open"),
        Phase("subscribe"),
        Phase("value", host="publish"),
        Phase("away"),
        Phase("back", host="publish"),
    ),
}
# A repeating scene states its own phase list: one scan phase and one announce phase per
# cycle, with the host's drop between them and its resume before the next cycle. Deriving it
# from `scene.cycles` is what keeps the phase list and the trace from disagreeing.
REPEATING_SCENES = frozenset({"recovery", "recovery-ten"})


def phases_for(scene: SceneEvidence) -> tuple[Phase, ...]:
    """The phase list one scene runs, static or derived from its declared cycle count."""
    if scene.kind in REPEATING_SCENES:
        cycles = scene.cycles
        if type(cycles) is not int or not 1 <= cycles <= 10:
            raise ValueError("a repeating scene must declare 1..10 cycles")
        phases: list[Phase] = []
        for index in range(cycles):
            if index == 0:
                phases.append(Phase(f"scan:{index}"))
            else:
                phases.append(Phase(f"scan:{index}", host="resume"))
            phases.append(Phase(f"announce:{index}", host="drop"))
        return tuple(phases)
    if scene.name not in PHASES:
        raise ValueError(
            f"the {scene.name} scene has no native plan yet; "
            f"planned: {sorted(PLANNED_SCENES)}"
        )
    return PHASES[scene.name]


PLANNED_SCENES = frozenset(PHASES) | REPEATING_SCENES
# What each scene kind must be handed about its GATT target. The lane never chooses a
# characteristic or a payload: the producer derives both from the fixture profile, and a key
# a scene does not use is refused rather than ignored.
# What each fault scene parks inside the firmware. A scene states its own operation and
# payload: a refused write parks a response write carrying the bytes it will ask for, and a
# cancellation parks a read.


def _ccc_request(mode: str, *, enabled: bool) -> bytes:
    if mode not in CCC_BITS:
        raise ValueError(f"unsupported notification mode {mode!r}")
    return CCC_BITS[mode] if enabled else bytes(2)


def fault_decision(kind: str) -> str:
    if kind not in FAULT_KINDS:
        raise ValueError(f"no fault decision for {kind!r}")
    return "commit" if kind == "cancellation" else "reject"


def _peer_hold_spec(
    kind: str,
    gatt: dict[str, str] | None,
    subscription: dict[str, str] | None,
) -> tuple[str, bytes, bytes | None]:
    """Which single-protocol ``nrfix gatt`` operation one fault scene parks."""
    if kind == "cancellation":
        return ("read", b"", None)
    if kind == "write-reject":
        if gatt is None:
            raise ValueError("a refused write needs the declared payload")
        return ("write", gatt["write"].encode("ascii"), None)
    if kind in {"ccc-enable-reject", "ccc-disable-reject"}:
        if subscription is None:
            raise ValueError(f"{kind} needs the profile-derived subscription target")
        mode = subscription["mode"]
        if kind == "ccc-enable-reject":
            return ("ccc", _ccc_request(mode, enabled=True), None)
        return (
            "ccc",
            bytes(2),
            _ccc_request(mode, enabled=True),
        )
    raise ValueError(f"no peer hold is declared for a {kind!r} scene")


class _NativePeerHold:
    """One guarded deferred fault hold over canonical ``NrfixGattController``."""

    def __init__(
        self,
        *,
        controller: NrfixGattController,
        role: str,
        target_uuid: str,
        operation: str,
        requested: bytes,
        decision: str,
        guard: Callable[[], None],
        deadline: float,
    ) -> None:
        self._controller = controller
        self.role = role
        self.target_uuid = target_uuid
        self.operation = operation
        self.requested = requested
        self.decision = decision
        self._guard = guard
        self._deadline = deadline
        self.seq: int | None = None
        self.arm_ack: dict[str, Any] | None = None
        self.held_event: dict[str, Any] | None = None
        self.terminal_event: dict[str, Any] | None = None

    def _timeout(self) -> float:
        return _remaining(self._deadline)

    def arm(self) -> None:
        self._guard()
        req = FaultRequest(
            operation=self.operation,
            role=self.role,
            decision=self.decision,
            att_error_code=REJECT_ATT_RESULT if self.decision == "reject" else 0x0E,
            hold_ms=30_000,
            defer=True,
        )
        self.seq, self.arm_ack = self._controller.arm_fault(
            req, timeout=self._timeout()
        )
        self._guard()

    def require_held(self) -> None:
        if self.seq is None:
            raise RuntimeError("cannot verify fault hold before arming")
        if self.held_event is not None:
            return
        self._guard()
        self.held_event = self._controller.wait_fault_held(
            self.seq, timeout=self._timeout()
        )
        self._guard()

    def resolve(self, decision: str) -> None:
        if self.seq is None:
            raise RuntimeError("cannot resolve fault hold before arming")
        self._guard()
        self.terminal_event = self._controller.resolve_fault(
            self.seq,
            decision=decision,
            att_error_code=REJECT_ATT_RESULT if decision == "reject" else 0,
            timeout=self._timeout(),
        )
        self._guard()

    def require_receipt(self, expected_op: str, expected_decision: str) -> None:
        if self.operation != expected_op:
            raise RuntimeError(
                f"peer hold operation mismatch: {self.operation!r} != {expected_op!r}"
            )
        if (
            self.arm_ack is None
            or self.held_event is None
            or self.terminal_event is None
        ):
            raise RuntimeError("incomplete single-protocol peer hold evidence")
        expected_code = FAULT_OUTCOME_CODE[expected_decision]
        outcome = self.terminal_event.get("outcome")
        if outcome != expected_code:
            raise RuntimeError(
                f"peer hold outcome mismatch: {outcome!r} != {expected_code!r} ({expected_decision})"
            )
        if expected_decision == "reject":
            code = self.terminal_event.get("att_code")
            if code != REJECT_ATT_RESULT:
                raise RuntimeError(
                    f"peer hold ATT code mismatch: {code!r} != {REJECT_ATT_RESULT}"
                )

    def evidence(self) -> dict[str, Any]:
        return {
            "role": self.role,
            "target_uuid": self.target_uuid,
            "operation": self.operation,
            "decision": self.decision,
            "requested_hex": self.requested.hex(),
            "seq": self.seq,
            "arm_ack": self.arm_ack,
            "held": self.held_event,
            "terminal": self.terminal_event,
        }


# Which scenes need a subscription target (`uuid`, `mode`, `value`). Stated rather than
# inferred from a phase name: a CCC scene happens to have a `collect` phase and a read/write
# scene does not, and a scene's target must never depend on that kind of coincidence.
SUBSCRIPTION_KINDS = frozenset(
    {
        "subscription",
        "ccc-enable-reject",
        "ccc-disable-reject",
        "background",
        "disconnect",
        # It subscribes to correlate the peer's CCCD with its own phase, and reads that CCCD
        # as a descriptor, so it needs both the subscription target and the read target.
        "descriptor-io",
    }
)
GATT_TARGET_KEYS: dict[str, frozenset[str]] = {
    "io": frozenset({"uuid", "write", "write_no_response"}),
    "link-facts": frozenset({"uuid", "write"}),
    "cancellation": frozenset({"uuid"}),
    "write-reject": frozenset({"uuid", "write"}),
    "recovery": frozenset({"uuid"}),
    # A subscription scene that also reads: the read names the same characteristic the
    # subscription was established on, so one profile-declared target serves both.
    "disconnect": frozenset({"uuid"}),
    "descriptor-io": DESCRIPTOR_TARGET_KEYS,
}
# A subscription scene's ledger is the App's own ordered record. Repeats (pulls) are
# collapsed before comparison, because how many pulls a scan needs is a property of the RF
# environment, not of the scene.
SCAN_LEDGER = (
    "start",
    "begin-scan",
    "scan-start-wait",
    "scan-pull",
    "scan-stop",
    "close",
)
SUBSCRIPTION_LEDGER = (
    "start",
    "begin-scan",
    "scan-start-wait",
    "scan-pull",
    "scan-stop",
    "connect",
    "connect-wait",
    "gatt-discover",
    "gatt-discover-wait",
    "notify-enable",
    "notify-enable-wait",
    "notify-pull",
    "notify-disable",
    "notify-disable-wait",
    "close",
)
# The read/write scene is the same prefix, then three reads separated by a with-response
# write and a without-response write that must each mutate what the subsequent read observes.
IO_LEDGER = (
    "start",
    "begin-scan",
    "scan-start-wait",
    "scan-pull",
    "scan-stop",
    "connect",
    "connect-wait",
    "gatt-discover",
    "gatt-discover-wait",
    "gatt-read",
    "gatt-read-wait",
    "gatt-write",
    "gatt-write-wait",
    "gatt-read",
    "gatt-read-wait",
    "gatt-write-no-response",
    "gatt-write-no-response-wait",
    "gatt-read",
    "gatt-read-wait",
    "rssi",
    "close",
)
# The cancellation scene's ledger has one *failed* wait by design (the cancelled read), so it
# cannot use a fixed all-succeeded template. It states the prefix every read/write scene
# shares, then whatever the two settled reads and the recovery read appended.
CANCELLATION_LEDGER_PREFIX = IO_LEDGER[:9]
# The read side of that record: the held read, the queued read (cancelled) and the recovery
# read, then the close. The cancel receipt and the cancelled wait settle independently, so
# both orders are this scene.
_CANCELLATION_TAIL = (
    "gatt-read",
    "gatt-read-wait",
    "gatt-read",
    "gatt-read-wait",
    "gatt-read-cancel",
    "gatt-read",
    "gatt-read-wait",
    "close",
)
_CANCELLATION_TAIL_SWAPPED = (
    "gatt-read",
    "gatt-read-wait",
    "gatt-read",
    "gatt-read-cancel",
    "gatt-read-wait",
    "gatt-read",
    "gatt-read-wait",
    "close",
)
CANCELLATION_LEDGER_TAILS = frozenset({_CANCELLATION_TAIL, _CANCELLATION_TAIL_SWAPPED})
CANCELLATION_READ_ACTIONS = frozenset(
    {"gatt-read", "gatt-read-wait", "gatt-read-cancel"}
)
# One cycle's record: the scan, the link, one read and the end. A repeating scene asserts
# this for every cycle's own ledger snapshot.
_RECOVERY_CYCLE_LEDGER = (
    "begin-scan",
    "scan-start-wait",
    "scan-pull",
    "scan-stop",
    "connect",
    "connect-wait",
    "gatt-discover",
    "gatt-discover-wait",
    "gatt-read",
    "gatt-read-wait",
)
_RECOVERY_LAST_CYCLE_LEDGER = _RECOVERY_CYCLE_LEDGER + ("close",)
# The background scene's record: one session, one scan, one link, one subscription, two pulls
# (collapsed to one `notify-pull` entry by `_collapse`), and one close — proving no silent
# reconnect or re-subscribe occurred across the background/foreground cycle.
BACKGROUND_LEDGER = (
    "start",
    "begin-scan",
    "scan-start-wait",
    "scan-pull",
    "scan-stop",
    "connect",
    "connect-wait",
    "gatt-discover",
    "gatt-discover-wait",
    "notify-enable",
    "notify-enable-wait",
    "notify-pull",
    "close",
)
# The write-reject scene's record: the same prefix, then a read, a refused write whose wait
# is the one failed action, a read that proves nothing moved, and a write that succeeds.
WRITE_REJECT_LEDGER = CANCELLATION_LEDGER_PREFIX + (
    "gatt-read",
    "gatt-read-wait",
    "gatt-write",
    "gatt-write-wait",
    "gatt-read",
    "gatt-read-wait",
    "gatt-write",
    "gatt-write-wait",
    "gatt-read",
    "gatt-read-wait",
    "close",
)
# The operator's own end: the read proving the link worked, the subscription that made the
# lane a fact, the one emitted value, and then the command this scene itself submitted. The
# ledger is the second witness that the end was a command, not an observation — a peer-initiated
# end has no `disconnect` entry at all (see `_RECOVERY_CYCLE_LEDGER`).
DISCONNECT_LEDGER = (
    "start",
    "begin-scan",
    "scan-start-wait",
    "scan-pull",
    "scan-stop",
    "connect",
    "connect-wait",
    "gatt-discover",
    "gatt-discover-wait",
    "gatt-read",
    "gatt-read-wait",
    "notify-enable",
    "notify-enable-wait",
    "notify-pull",
    "disconnect",
    "disconnect-wait",
    "close",
)
# The connect the peer cannot answer: the App's own record is the preamble, a scan that
# reached the peer, one accepted submission, one failed wait — and nothing else. The attempt
# is only a submission: no discovery, read, write or subscription may follow it.
CONNECT_FAILURE_LEDGER = (
    "start",
    "begin-scan",
    "scan-start-wait",
    "scan-pull",
    "scan-stop",
    "connect",
    "connect-wait",
    "close",
)
# Cancelling an in-flight standing connect (`auto-connect`): the wait fails as cancelled while
# cancel-connect succeeds. Both relative orderings between auto-connect-wait and cancel-connect
# are accepted.
CANCEL_CONNECT_LEDGERS = frozenset(
    {
        (
            "start",
            "begin-scan",
            "scan-start-wait",
            "scan-pull",
            "scan-stop",
            "auto-connect",
            "auto-connect-wait",
            "cancel-connect",
            "close",
        ),
        (
            "start",
            "begin-scan",
            "scan-start-wait",
            "scan-pull",
            "scan-stop",
            "auto-connect",
            "cancel-connect",
            "auto-connect-wait",
            "close",
        ),
    }
)
# Facts about the link, in the order the scene asks for them: query before request (the
# baseline a request must move), and the cache refresh last, because invalidating the topology
# is the one fact that can retire the platform's own GATT handles.
LINK_FACTS_LEDGER = (
    "start",
    "begin-scan",
    "scan-start-wait",
    "scan-pull",
    "scan-stop",
    "connect",
    "connect-wait",
    "mtu-query",
    "mtu-query-wait",
    "mtu-request",
    "mtu-request-wait",
    # The same query again: the second read is the request's *effect*, not its receipt.
    "mtu-query",
    "mtu-query-wait",
    "phy-query",
    "phy-query-wait",
    "phy-request",
    "phy-request-wait",
    "phy-query",
    "phy-query-wait",
    "priority",
    "priority-wait",
    "refresh",
    "refresh-wait",
    "gatt-discover",
    "gatt-discover-wait",
    "gatt-write",
    "gatt-write-wait",
    "gatt-read",
    "gatt-read-wait",
    "close",
)
# The CCCD scene's record: four descriptor reads, each placed where it proves something.
# The order is the plan's order, not a convenient one: read the cleared CCCD *before* the
# direct write (so a cleared value cannot be our own write's doing), and read it again after
# the write (so "unchanged" is a fresh read, not a carried-over value).
DESCRIPTOR_IO_LEDGER = (
    "start",
    "begin-scan",
    "scan-start-wait",
    "scan-pull",
    "scan-stop",
    "connect",
    "connect-wait",
    "gatt-discover",
    "gatt-discover-wait",
    "descriptor-read",
    "descriptor-read-wait",
    "notify-enable",
    "notify-enable-wait",
    "descriptor-read",
    "descriptor-read-wait",
    "notify-disable",
    "notify-disable-wait",
    "descriptor-read",
    "descriptor-read-wait",
    "descriptor-write",
    "descriptor-write-wait",
    # `cccd-unchanged` and `cud-initial` are adjacent descriptor reads, so `_collapse_retries`
    # collapses them into one pair; `descriptorReadTotal` monotonicity proves all 6 reads ran.
    "descriptor-read",
    "descriptor-read-wait",
    "descriptor-write",
    "descriptor-write-wait",
    "descriptor-read",
    "descriptor-read-wait",
    "close",
)
# Unified inventory + adopt + no-scan reconnect record: one scan, one link, connected
# inventory query, key adopt (synchronous), platform adopt (operation), bonded & companion
# queries, disconnect, and a second connect with zero scan commands in between.
INVENTORY_ADOPT_LEDGER = (
    "start",
    "begin-scan",
    "scan-start-wait",
    "scan-pull",
    "scan-stop",
    "connect",
    "connect-wait",
    "devices-query",
    "devices-query-wait",
    "adopt",
    "adopt-platform",
    "adopt-platform-wait",
    "devices-query",
    "devices-query-wait",
    "devices-query",
    "devices-query-wait",
    "disconnect",
    "disconnect-wait",
    "connect",
    "connect-wait",
    "close",
)
# The standing-request scene: both Android and iOS natively support standing auto-connect,
# so both platforms must record a succeeded auto-connect submission and wait.
AUTO_CONNECT_LEDGER = (
    "start",
    "begin-scan",
    "scan-start-wait",
    "scan-pull",
    "scan-stop",
    "auto-connect",
    "auto-connect-wait",
    "close",
)
# A platform's own "this capability does not exist here", as the Rust engine composes it.
UNSUPPORTED_CODE = "bleng.dispatch_rejected.not_supported"


def is_not_supported(value: str) -> bool:
    """Whether a failure identity or ledger detail names the platform's own `not_supported`.

    The Rust engine composes the code as `<path>.not_supported`: `bleng.dispatch_rejected.…` when
    the engine refuses a submission, and `bleng.operation.…` when the backend reports the refusal
    as the operation's own terminal (Android's adapter power request takes that path). One answer,
    two shapes — so this checks the terminal segment of the *code*, never the message, and never
    one full string: matching that single string judged a correct platform refusal as a failure
    (measured on `adapter-control`, 2026-11-26).
    """
    code = value.split(":", 1)[0].strip()
    return code == "not_supported" or code.endswith(".not_supported")


_MTU_LIMITS = re.compile(r"(?:[0-9]+|none)/(?:[0-9]+|none)")
_PHY_PAIR = re.compile(r"(?:le1m|le2m|leCoded)/(?:le1m|le2m|leCoded)")


_UNSAFE = re.compile(r"[^a-z0-9]+")
# The two shapes `runStatus.ts` reads out of a failure sentence. Kept next to the reader
# below rather than beside the token reader a peer's end uses: that one answers "which
# status did the platform report", this one answers "what does the projection render".
_RECORDED_PLATFORM = re.compile(r"\[([^/\]\s:]+)/([^\]\s:]+)")
_RECORDED_DOMAIN = re.compile(r"^([a-z]+)/([a-z0-9_.]+)")


def _slug(value: str) -> str:
    return _UNSAFE.sub("-", value.casefold()).strip("-")[:48] or "attachment"


def _collapse(actions: list[tuple[str, str]]) -> list[str]:
    """The ordered action names, with consecutive repeats folded to one."""
    names: list[str] = []
    for action, _ in actions:
        if not names or names[-1] != action:
            names.append(action)
    return names


def _collapse_retries(names: list[str]) -> list[str]:
    """Fold a command's repeated `X, X-wait` pairs into one logical command.

    A `tapUntil` step re-taps its control whenever the condition is not yet visible, so the
    App can legitimately record `read, read-wait, read, read-wait` for *one* command the host
    asked for. That is one command observed until it settled, not two commands: how many taps
    the RF and the platform's own cache needed is a property of the run, not of the scene.
    The fold is deliberately narrow — only a name followed by its own `-wait` — so an
    unrelated pair of same-named commands can never be merged.
    """
    folded = list(names)
    changed = True
    while changed and len(folded) >= 4:
        changed = False
        for index in range(len(folded) - 3):
            action, wait = folded[index], folded[index + 1]
            if (
                wait == f"{action}-wait"
                and folded[index + 2] == action
                and folded[index + 3] == wait
            ):
                del folded[index + 2 : index + 4]
                changed = True
                break
    return folded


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


class NativeSceneDriver:
    """One in-process driver phase at a time; nothing resident, nothing to retire.

    A subclass states the three facts this module cannot know: `kind`/`record_scope` (what the
    driver record calls itself), `_artifact()` (the exact bytes that ran, and its hash), and
    `_run_phase` (how one plan becomes one receipt). Everything else — validation, phase
    sequencing, host actions and the observation derivations — is shared.
    """

    # The evidence vocabulary's driver-kind token and the record's own scope.
    kind: str = ""
    record_scope: str = ""
    # Concrete mobile platform (`"ios"` or `"android"`) when known; enables strict
    # platform-specific capability expectations (e.g. Android must execute MTU/priority/refresh
    # and bonded/companion queries; iOS must refuse them with `not_supported`).
    platform_name: str | None = None
    # Some platforms start a fresh App process per run (an instrumented test runs inside the
    # App's own process). Their scene is therefore one process with in-band host actions;
    # a platform that attaches to a resident process runs one plan per phase instead.
    one_process: bool = False

    def __init__(
        self,
        *,
        scene: SceneEvidence,
        device: str,
        app_id: str,
        output: Path,
        cwd: Path,
        fresh_install: bool = True,
        expected_local_name: str | None = None,
        service_filter: str | None = None,
        subscription: dict[str, str] | None = None,
        gatt: dict[str, str] | None = None,
        expected_service_data: tuple[str, bytes] | None = None,
        expected_manufacturer_data: tuple[int, bytes] | None = None,
    ) -> None:
        self._phases = phases_for(scene)
        if type(fresh_install) is not bool:
            raise ValueError("fresh_install must be an explicit bool")
        # Every planned scene starts by finding the declared peer, so an unnamed scan would
        # pass on any nearby radio and prove nothing about the DUT.
        if type(expected_local_name) is not str or not expected_local_name.strip():
            raise ValueError("the scene requires the fixture's expected local name")
        for name, value in (
            ("expected_local_name", expected_local_name),
            ("service_filter", service_filter),
        ):
            if value is not None and (type(value) is not str or not value.strip()):
                raise ValueError(f"{name} must be a non-empty string or absent")
        if expected_service_data is not None:
            uuid, payload = expected_service_data
            if type(uuid) is not str or not uuid:
                raise ValueError("expected_service_data needs a uuid string")
            if type(payload) is not bytes:
                raise ValueError("expected_service_data payload must be bytes")
        self._expected_service_data = expected_service_data
        if expected_manufacturer_data is not None:
            company_id, mfg_payload = expected_manufacturer_data
            if type(company_id) is not int or not (0 <= company_id <= 0xFFFF):
                raise ValueError("expected_manufacturer_data needs a uint16 company_id")
            if type(mfg_payload) is not bytes:
                raise ValueError("expected_manufacturer_data payload must be bytes")
        self._expected_manufacturer_data = expected_manufacturer_data
        subscription_scene = scene.kind in SUBSCRIPTION_KINDS
        if subscription_scene:
            if type(subscription) is not dict or set(subscription) != {
                "uuid",
                "mode",
                "value",
            }:
                raise ValueError(
                    "a subscription scene needs the profile-derived uuid/mode/value"
                )
            if subscription["mode"] not in ("notification", "indication"):
                raise ValueError("unsupported subscription mode")
        elif subscription is not None:
            raise ValueError("this scene declares no subscription")
        required_gatt = GATT_TARGET_KEYS.get(scene.kind)
        if required_gatt is not None:
            if type(gatt) is not dict or set(gatt) != required_gatt:
                raise ValueError(
                    f"the {scene.kind} scene needs the profile-derived "
                    f"{sorted(required_gatt)} target"
                )
            if type(gatt["uuid"]) is not str or not gatt["uuid"].strip():
                raise ValueError("the GATT target needs a characteristic UUID")
            if scene.kind == "descriptor-io":
                assert subscription is not None
                require_descriptor_target(gatt, subscription)
            if "write" in required_gatt:
                text = gatt["write"]
                max_len = 244 if scene.kind == "link-facts" else 16
                # The App's write input encodes UTF-8 text, so a payload that is not printable
                # ASCII could not be declared through this surface; refuse rather than write
                # something else.
                if (
                    type(text) is not str
                    or not text
                    or len(text) > max_len
                    or text.strip() != text
                    or not text.isprintable()
                    or not text.isascii()
                ):
                    raise ValueError(
                        f"the io write payload must be 1..{max_len} printable ASCII bytes"
                    )
            if "write_no_response" in required_gatt:
                nr_text = gatt["write_no_response"]
                if (
                    type(nr_text) is not str
                    or not nr_text
                    or len(nr_text) > 16
                    or nr_text.strip() != nr_text
                    or not nr_text.isprintable()
                    or not nr_text.isascii()
                ):
                    raise ValueError(
                        "the io write_no_response payload must be 1..16 printable ASCII bytes"
                    )
                if "write" in required_gatt and nr_text == gatt["write"]:
                    raise ValueError(
                        "the io write_no_response payload must differ from write"
                    )
        elif gatt is not None:
            raise ValueError("this scene declares no read/write target")
        self._scene = scene
        self._device = device
        self._app_id = app_id
        self._output = output.absolute()
        self._cwd = cwd.absolute()
        self._fresh_install = fresh_install
        self._expected_local_name = expected_local_name
        self._service_filter = service_filter
        self._subscription = subscription
        self._gatt = gatt
        self._hold: _NativePeerHold | None = None
        self._host_actions: list[dict[str, Any]] = []
        self._completed_handoffs: list[str] = []
        self._handoff_deadline: float | None = None
        self._run_id: str | None = None
        self._driven = False
        # Row -> phase, in the order `_merged_steps` emitted them. One-process scenes are
        # sliced back into phase views from this, so the plan and the slice can never
        # disagree about where a phase begins.
        self._merged_origin: list[dict[str, Any]] = []
        # The one run a one-process scene performed, unsliced: the run itself is what a
        # reviewer reads first, and every phase view is a derivation of it.
        self._run_document: dict[str, Any] | None = None

    # -- platform seams -------------------------------------------------------

    def _artifact(self) -> dict[str, Any]:
        """The exact artifact this lane runs, by kind and hash, for handoff and record."""
        raise NotImplementedError

    def _require_artifact(self) -> None:
        """Re-prove locally that the artifact has not changed (arms the driver)."""
        raise NotImplementedError

    def _require_platform(self, *, platform: str, candidate: Any, phone: Any) -> None:
        """Refuse a platform, candidate owner or phone lease this lane cannot drive."""
        raise NotImplementedError

    def _bind_candidate(
        self, candidate: Any, *, require_owner: Callable[[], None], deadline: float
    ) -> Callable[[], None]:
        """Take the App this run installed and launched, without a remote driver."""
        raise NotImplementedError

    def _run_phase(
        self, phase: Phase, raw: Path, options: dict[str, Any], *, timeout: float
    ) -> dict[str, Any]:
        """Run one plan and return the driver's published result."""
        raise NotImplementedError

    def _run_scene_plan(
        self,
        raw: Path,
        options: dict[str, Any],
        *,
        timeout: float,
        on_handoff: Callable[[str], None],
    ) -> dict[str, Any]:
        """Run the whole scene as one plan, pausing for each host action in band."""
        raise NotImplementedError

    def _phase_extra(self, result: dict[str, Any]) -> dict[str, Any]:
        """Per-phase record fields this lane's executor can state; nothing by default."""
        return {}

    def _publish_diagnostics(
        self, raw: Path, phase: Phase, result: dict[str, Any]
    ) -> None:
        """Copy a phase's bounded textual diagnostics beside the receipts."""

    # -- identity -------------------------------------------------------------

    def _plans(self) -> dict[str, tuple[dict[str, Any], ...]]:
        return plans(
            fresh_install=self._fresh_install,
            attach=True,
            expected_local_name=self._expected_local_name,
            service_filter=self._service_filter,
            subscription=self._subscription,
            gatt=self._gatt,
            scene=self._scene.name,
            cycles=self._scene.cycles,
        )

    def _steps(self, phase: Phase) -> tuple[dict[str, Any], ...]:
        plans = self._plans()
        name = self._plan_name(phase)
        if name not in plans:
            raise RuntimeError(f"the driver lane has no plan {name!r}")
        return plans[name]

    @property
    def session(self) -> str:
        if self._run_id is None:
            raise RuntimeError("the native driver has no scene run yet")
        return f"{self.kind}:{self._run_id}"

    def require_handoff(
        self,
        *,
        platform: str,
        candidate: Any,
        phone: Any,
        run_id: str,
        app_id: str,
        deadline: float,
    ) -> dict[str, Any]:
        self._require_platform(platform=platform, candidate=candidate, phone=phone)
        if app_id != self._app_id or phone.device != self._device:
            raise RuntimeError("native driver device/App identity differs from the run")
        _remaining(deadline)
        if self._driven or self._run_id is not None:
            raise RuntimeError("the native driver is one-shot per scene")
        self._handoff_deadline = deadline
        self._run_id = run_id
        return self._handoff_document()

    def _handoff_document(self) -> dict[str, Any]:
        return {
            "kind": self.kind,
            "session_id": self.session,
            **self._artifact(),
            "plan": self._scene.name,
            "phases": [phase.name for phase in self._phases],
            "steps": sum(len(self._steps(phase)) for phase in self._phases),
            "fresh_install": self._fresh_install,
            "subscription": None
            if self._subscription is None
            else {
                "uuid": self._subscription["uuid"],
                "mode": self._subscription["mode"],
            },
            "gatt": None
            if self._gatt is None
            else {
                "uuid": self._gatt["uuid"],
                "write_bytes": len(self._gatt["write"])
                if "write" in self._gatt
                else None,
                **(
                    {"write_no_response_bytes": len(self._gatt["write_no_response"])}
                    if "write_no_response" in self._gatt
                    else {}
                ),
            },
        }

    def arm(self, deadline: float) -> None:
        """Re-verify locally: the pinned artifact is unchanged and time remains.

        There is no remote session to re-prove and no HTTP budget to narrow. The App's own
        identity is the candidate's checkpoint at the scene boundaries.
        """
        self._require_artifact()
        _remaining(deadline)

    # -- ownership ------------------------------------------------------------

    def bind(
        self,
        candidate: Any,
        *,
        require_owner: Callable[[], None],
        deadline: float,
    ) -> Callable[[], None]:
        return self._bind_candidate(
            candidate, require_owner=require_owner, deadline=deadline
        )

    def click_identity(self) -> Callable[[], None] | None:
        # An in-process target owns the taps it makes, so it cannot re-prove the process
        # between them. The identity checkpoint brackets the scene instead.
        return None

    # -- scene ----------------------------------------------------------------

    def _plan_document(self) -> dict[str, Any]:
        return {
            "schema_version": 1,
            "scene": self._scene.name,
            "attach": True,
            "fresh_install": self._fresh_install,
            "phases": [
                {
                    "name": phase.name,
                    "host": phase.host,
                    "steps": list(self._steps(phase)),
                }
                for phase in self._phases
            ],
        }

    def drive(self, scene: SceneEvidence, options: dict[str, Any]) -> None:
        if scene is not self._scene:
            raise RuntimeError("native driver scene differs from the prepared scene")
        if self._driven:
            raise RuntimeError("the native driver is one-shot per scene")
        self._driven = True
        self._output.mkdir(mode=0o700, parents=True, exist_ok=False)
        timeout = options["timeout"]
        if (
            type(timeout) not in (int, float)
            or not math.isfinite(timeout)
            or timeout <= 0
        ):
            raise ValueError("the scene needs a finite positive budget")
        deadline = options.get("deadline")
        _remaining(deadline)
        # Pin both limits once. Plan publication, phases and handoffs spend the
        # same budget, even if the platform holds on to its copy of the options.
        deadline = min(deadline, time.monotonic() + timeout)
        if self._handoff_deadline is not None:
            deadline = min(deadline, self._handoff_deadline)
        options = {**options, "deadline": deadline}
        expected = [phase.host for phase in self._phases if phase.host is not None]
        completed = self._completed_handoffs
        handoff_error: BaseException | None = None

        def handoff(action: str) -> None:
            nonlocal handoff_error
            if handoff_error is not None:
                raise handoff_error
            try:
                index = len(completed)
                if index >= len(expected) or action != expected[index]:
                    raise RuntimeError(
                        f"unexpected host handoff {action!r} after {completed!r}, "
                        f"expected {expected!r}"
                    )
                self._host_action(action, options)
            except BaseException as error:
                # A failed or uncertain mutation cannot be retried by the IPC loop.
                handoff_error = error
                raise
            completed.append(action)

        publish_new_json(self._output / "plan.json", self._plan_document())
        # The raw runs (xcresult, xcodebuild log, staged xctestrun) are tool storage, not
        # evidence: they stay outside the bundle so a replay reads the derived witnesses
        # below rather than a multi-gigabyte result bundle.
        per_phase: dict[str, dict[str, Any]] = {}
        failure: BaseException | None = None
        observations: list[str] = []
        with tempfile.TemporaryDirectory(prefix="bleng-scene-") as temporary:
            raw = Path(temporary)
            try:
                if self.one_process:
                    # The whole scene is one process, with the host's actions announced and
                    # confirmed inside it. The single receipt is then sliced back into the
                    # phase views the trace derivations already expect, so a scene's meaning
                    # is identical on both platforms.
                    try:
                        remaining = _remaining(deadline)
                        merged = self._run_scene_plan(
                            raw,
                            {**options, "timeout": remaining},
                            timeout=remaining,
                            on_handoff=handoff,
                        )
                        self._run_document = merged
                        if handoff_error is not None:
                            raise handoff_error
                        merged_verdict = (
                            (merged.get("receipt") or {}).get("verdict")
                            if isinstance(merged.get("receipt"), dict)
                            else None
                        )
                        if (
                            scene.kind in FAULT_KINDS
                            and merged.get("status") == "passed"
                            and merged_verdict == "passed"
                        ):
                            require_plan_receipt(
                                merged["receipt"],
                                driver=self._artifact()["driver"],
                                run_id=self._run_id,
                                scene=scene.name,
                                steps=self._merged_steps(),
                            )
                        per_phase = self._split_phases(merged)
                        if merged.get("status") != "passed" or (
                            merged_verdict is not None and merged_verdict != "passed"
                        ):
                            detail = (
                                merged.get("failure")
                                or (merged.get("receipt") or {}).get("failure")
                                or f"status={merged.get('status')!r} verdict={merged_verdict!r}"
                            )
                            raise RuntimeError(
                                f"the in-process scene runner did not pass: {detail}"
                            )
                    except BaseException:
                        # The executor publishes its own result even when it fails, and that
                        # is what explains the failure in the bundle. Slicing can fail too,
                        # and the whole receipt is still the only thing that says why.
                        try:
                            retained = self._retained(
                                raw / self._scene.name / str(self._run_id)
                            )
                        except RuntimeError:
                            retained = None
                        if retained is not None:
                            keep = self._run_document or retained
                            self._run_document = keep
                            per_phase.setdefault(self._phases[0].name, keep)
                        raise
                else:
                    for phase in self._phases:
                        if phase.host is not None:
                            handoff(phase.host)
                        try:
                            remaining = _remaining(deadline)
                            per_phase[phase.name] = self._run_phase(
                                phase,
                                raw,
                                {**options, "timeout": remaining},
                                timeout=remaining,
                            )
                        except BaseException:
                            # The lane publishes its own result even when the phase fails, and
                            # that result is what explains the failure in the bundle. Keeping
                            # it is best effort: a phase that never started has none, and the
                            # original failure must survive either way.
                            try:
                                per_phase[phase.name] = self._retained(
                                    raw / phase.name / str(self._run_id)
                                )
                            except RuntimeError:
                                pass
                            raise
                _remaining(deadline)
                if completed != expected:
                    raise RuntimeError(
                        f"incomplete host handoffs: completed {completed!r}, expected {expected!r}"
                    )
                if scene.kind in FAULT_KINDS:
                    if self._hold is None:
                        raise RuntimeError("missing peer hold receipt")
                    operation, _, _ = _peer_hold_spec(
                        scene.kind, self._gatt, self._subscription
                    )
                    self._hold.require_receipt(operation, fault_decision(scene.kind))
                observations = self._observations(per_phase)
                if scene.kind in FAULT_KINDS:
                    self._require_fault_target(per_phase, operation)
            except BaseException as error:  # noqa: BLE001 -- publish, then re-raise
                failure = error
            self._publish(raw, scene, per_phase, failure)
        if failure is not None:
            raise failure
        for observation in observations:
            options["observations"].append(observation)

    def _plan_name(self, phase: Phase) -> str:
        """The plan's identity: the scene alone when it has one phase, else scene.phase."""
        return (
            self._scene.name
            if len(self._phases) == 1
            else (f"{self._scene.name}.{phase.name}")
        )

    def _merged_steps(self) -> tuple[dict[str, Any], ...]:
        """Every phase's steps in order, with a `handoff` step where the host must act.

        In a one-process scene every read lands in one receipt, so a read name that appears in
        two phases would overwrite the earlier value. Each read is therefore emitted under
        `<phase>::<name>` and `_split_phases` renames it back, which keeps both the receipt and
        the per-phase views exactly what a per-phase run would have produced.
        """
        origin: list[dict[str, Any]] = []
        steps: list[dict[str, Any]] = []
        for phase_index, phase in enumerate(self._phases):
            if phase.host is not None:
                steps.append(handoff_step(phase.host))
                origin.append({"phase": phase.name, "step": None})
            previous_was_background = phase_index > 0 and any(
                step.get("op") == "background"
                for step in self._steps(self._phases[phase_index - 1])
            )
            for step in self._steps(phase):
                if (
                    phase_index > 0
                    and not previous_was_background
                    and step.get("op") == "activate"
                ):
                    continue
                emitted = dict(step)
                if self._prefix_reads and step.get("op") == "read":
                    name = step.get("as")
                    if type(name) is str and name:
                        emitted["as"] = f"{phase.name}::{name}"
                steps.append(emitted)
                origin.append({"phase": phase.name, "step": step})
        self._merged_origin = origin
        return tuple(steps)

    @property
    def _prefix_reads(self) -> bool:
        """Only a multi-phase one-process scene can collide on a read name."""
        return self.one_process and len(self._phases) > 1

    @staticmethod
    def _attach_plan_steps(
        result: dict[str, Any], steps: Sequence[dict[str, Any]]
    ) -> dict[str, Any]:
        """Re-attach the plan step to each row of a flat executor receipt.

        A one-process executor (Android) returns rows that are sliced back into phase views by
        `_split_phases`, which attaches the plan step. A per-phase executor (the iOS XCTest
        lane) runs one plan per phase and publishes the same flat row shape, but there is no
        merge to slice; without this the derivations cannot read the plan's `id`, `enabled`,
        `for` or `waitAny` fields, and the scan's `tapUntil` row looks absent.

        A row that already carries `step` (the older iOS receipt shape) is left unchanged, so
        both executor generations decode against the same vocabulary.
        """
        receipt = result.get("receipt")
        if type(receipt) is not dict:
            return result
        rows = receipt.get("steps")
        if type(rows) is not list:
            return result
        for row, step in zip(rows, steps):
            if type(row) is dict and "step" not in row:
                row["step"] = step
        return result

    def _split_phases(self, merged: dict[str, Any]) -> dict[str, dict[str, Any]]:
        """Cut one process-wide receipt into the per-phase views the trace reads.

        Values are the reads each phase performed (restored to their plan-local names) and
        `steps` are that phase's own rows with the plan's original step objects, so a
        derivation sees exactly what it would have seen from a per-phase run.

        The slice boundaries come from `_merged_origin`, the same list the plan was built
        from, so a phase without a host action is simply a phase without a handoff row —
        not an arithmetic special case. A *failed* receipt is a prefix of its plan and is
        sliced as far as it goes; only a receipt that claims to have passed must be whole.
        """
        receipt = merged.get("receipt")
        if type(receipt) is not dict or type(receipt.get("steps")) is not list:
            raise RuntimeError("the merged scene receipt is incomplete")
        if not self._merged_origin:
            raise RuntimeError("the merged plan was never built for this driver")
        rows = receipts.steps(receipt)
        values = receipts.observations(receipt) or {}
        if len(rows) > len(self._merged_origin):
            raise RuntimeError("the merged scene receipt is longer than the plan")
        if (
            len(rows) < len(self._merged_origin)
            and receipts.verdict(receipt) == "passed"
        ):
            raise RuntimeError("the merged scene receipt is shorter than the plan")
        grouped: dict[str, list[tuple[Any, dict[str, Any]]]] = {
            phase.name: [] for phase in self._phases
        }
        for index, origin in enumerate(self._merged_origin):
            step = origin.get("step")
            if step is None:  # a handoff row carries no plan step of its own
                continue
            row = rows[index] if index < len(rows) else None
            grouped[origin["phase"]].append((row, step))
        per_phase: dict[str, dict[str, Any]] = {}
        for phase in self._phases:
            steps = self._steps(phase)
            rows_for_phase = grouped[phase.name]
            reads: dict[str, Any] = {}
            sliced: list[dict[str, Any]] = []
            for row, step in rows_for_phase:
                if row is None:
                    break  # a failed receipt stops mid-plan; the rest never happened
                if type(row) is dict:
                    sliced.append({**row, "step": step})
                else:
                    sliced.append(row)
                if step.get("op") != "read":
                    continue
                name = step.get("as")
                key = f"{phase.name}::{name}" if self._prefix_reads else name
                if key in values:
                    reads[str(name)] = values[key]
            per_phase[phase.name] = {
                **merged,
                "receipt": {**receipt, "steps": sliced, "observations": reads},
                # The plan this view is decoded against is the phase's own steps, so the
                # projection keys are the plan's own read names again.
                "projection": decode_projection(
                    {"steps": list(steps)},
                    {"observations": reads},
                    # The whole receipt was already decoded strictly by the executor; this
                    # view is a derivation of it, so a read that phase never performed is
                    # simply absent here.
                    partial=True,
                ),
            }
        return per_phase

    @staticmethod
    def _retained(run_dir: Path) -> dict[str, Any]:
        path = run_dir / "result.json"
        if not path.is_file():
            raise RuntimeError("the scene driver published no result at all")
        return json.loads(path.read_text(encoding="utf-8"))

    def _host_action(self, action: str, options: dict[str, Any]) -> None:
        """Perform the host's own single-protocol ``nrfix gatt`` step between App phases."""
        deadline = options.get("deadline")
        _remaining(deadline)
        controller: NrfixGattController = options["fixture"]

        def require_authority() -> None:
            options["require_app_authority"]()
            _remaining(deadline)

        if action == "publish":
            if self._subscription is None:
                raise RuntimeError("this scene declares no fixture emission")
            role = self._scene.characteristic_role
            if role is None:
                raise ValueError("the scene declares no characteristic role")
            mode = (
                "indicate"
                if self._subscription.get("mode") == "indication"
                else "notify"
            )
            payload = bytes.fromhex(self._subscription["value"])
            require_authority()
            ack = controller.publish(
                role, payload, mode=mode, timeout=_remaining(deadline)
            )
            require_authority()
            self._host_actions.append(
                {
                    "action": "publish",
                    "role": role,
                    "mode": mode,
                    "value_hex": payload.hex(),
                    "event": ack,
                }
            )
            return
        if action == "drop":
            require_authority()
            disconnected = controller.end_link(
                reason=0x13, timeout=_remaining(deadline)
            )
            require_authority()
            self._host_actions.append({"action": "drop", "event": disconnected})
            return
        if action == "withdraw":
            require_authority()
            updated = controller.update_advertising(
                self._expected_local_name or "RF-Withdrawn",
                connectable=False,
                timeout=_remaining(deadline),
            )
            require_authority()
            self._host_actions.append({"action": "withdraw", "event": updated})
            return
        if action == "resume":
            require_authority()
            if self._scene.kind == "inventory-adopt":
                controller.wait_disconnected(timeout=min(_remaining(deadline), 30.0))
                require_authority()
            updated = controller.update_advertising(
                self._expected_local_name or "RF-Test-A",
                connectable=True,
                timeout=_remaining(deadline),
            )
            require_authority()
            self._host_actions.append({"action": "resume", "event": updated})
            return
        if action in {"hold-arm", "hold-verify", "hold-release", "hold-reject"}:
            hold = self._peer_hold(options)
            if action == "hold-arm":
                hold.arm()
            elif action == "hold-verify":
                hold.require_held()
            elif action == "hold-release":
                hold.resolve("commit")
            else:
                hold.require_held()
                hold.resolve("reject")
            self._host_actions.append({"action": action, "seq": hold.seq})
            return
        raise RuntimeError(f"unknown host action {action!r}")

    def _require_fault_target(self, phases: dict, operation: str) -> None:
        target = self._subscription if operation == "ccc" else self._gatt
        assert target is not None
        uuid = target["uuid"]
        self._assert_fact(phases["open"]["projection"], "topology", "gattTarget", uuid)

    def _peer_hold(self, options: dict[str, Any]) -> _NativePeerHold:
        """The one deferred hold this scene may arm over ``NrfixGattController``."""
        if self._hold is None:
            role = self._scene.characteristic_role
            if role is None:
                raise ValueError("the scene declares no characteristic role")
            operation, requested, _ = _peer_hold_spec(
                self._scene.kind, self._gatt, self._subscription
            )
            target = self._subscription if operation == "ccc" else self._gatt
            assert target is not None
            self._hold = _NativePeerHold(
                controller=options["fixture"],
                role=role,
                target_uuid=target["uuid"],
                operation=operation,
                requested=requested,
                decision=fault_decision(self._scene.kind),
                guard=options["require_app_authority"],
                deadline=options["deadline"],
            )
        return self._hold

    # -- trace ----------------------------------------------------------------

    def _observations(self, per_phase: dict[str, dict[str, Any]]) -> list[str]:
        if self._scene.kind == "scan":
            return self._scan_observations(per_phase)
        if self._scene.kind == "io":
            return self._io_observations(per_phase)
        if self._scene.kind == "cancellation":
            return self._cancellation_observations(per_phase)
        if self._scene.kind == "write-reject":
            return self._write_reject_observations(per_phase)
        if self._scene.kind in REPEATING_SCENES:
            return self._recovery_observations(per_phase)
        if self._scene.kind == "ccc-enable-reject":
            return self._ccc_enable_observations(per_phase)
        if self._scene.kind == "ccc-disable-reject":
            return self._ccc_disable_observations(per_phase)
        if self._scene.kind == "background":
            return self._background_observations(per_phase)
        if self._scene.kind == "subscription":
            return self._subscription_observations(per_phase)
        if self._scene.kind == "disconnect":
            return self._disconnect_observations(per_phase)
        if self._scene.kind == "connect-failure":
            return self._connect_failure_observations(per_phase)
        if self._scene.kind == "cancel-connect":
            return self._cancel_connect_observations(per_phase)
        if self._scene.kind == "link-facts":
            return self._link_facts_observations(per_phase)
        if self._scene.kind == "descriptor-io":
            return self._descriptor_io_observations(per_phase)
        if self._scene.kind == "inventory-adopt":
            return self._inventory_adopt_observations(per_phase)
        if self._scene.kind == "auto-connect":
            return self._auto_connect_observations(per_phase)
        raise RuntimeError(
            f"no observation derivation for a {self._scene.kind!r} scene"
        )

    def _scan_observations(self, per_phase: dict[str, dict[str, Any]]) -> list[str]:
        result = per_phase[self._phases[0].name]
        projection = result["projection"]
        observed = [
            self._no_session(projection),
            self._fact(projection, "started", "state", "started", "started"),
            self._fact(projection, "scanning", "scan", "running", "scan:running"),
        ]
        self._assert_fact(projection, "scanning", "failure", "none")
        matched = self._advertisement(result)
        observed.append(matched)
        observed.append(
            self._fact(projection, "stopped", "scan", "stopped", "scan:stopped")
        )
        observed.append(self._fact(projection, "closed", "state", "closed", "closed"))
        self._require_ledger(result, SCAN_LEDGER)
        return self._require_trace(observed)

    def _background_observations(
        self, per_phase: dict[str, dict[str, Any]]
    ) -> list[str]:
        """The link and its subscription outlive a background/foreground cycle.

        The host emits while the App is away, so the second value can only arrive after the
        App returns — a value that arrived without it would describe a link that never left.
        Every assertion is the App's own report; the fixture's publish is what makes a silent
        loss visible instead of indistinguishable from a scene that never asked.
        """
        opened = per_phase["open"]
        value = per_phase["value"]
        away = per_phase["away"]
        back = per_phase["back"]
        assert self._subscription is not None
        mode = self._subscription["mode"]
        first = opened["projection"]
        observed = [
            self._no_session(first),
            self._fact(first, "started", "state", "started", "started"),
            self._fact(first, "scanning", "scan", "running", "scan:running"),
        ]
        self._assert_fact(first, "scanning", "failure", "none")
        observed.append(self._advertisement(opened))
        observed.append(self._fact(first, "stopped", "scan", "stopped", "scan:stopped"))
        observed.append(
            self._fact(first, "linked", "link", "connected", "link:connected")
        )
        observed.append(self._fact(first, "topology", "gatt", "ready", "gatt:ready"))
        self._assert_fact(first, "topology", "gattMatch", "one")
        properties = self._value(first, "topology", "gattProps").split(",")
        capability = "indicate" if mode == "indication" else "notify"
        if capability not in properties:
            raise RuntimeError(
                f"the declared characteristic reports {properties}; this scene requires "
                f"{capability!r}"
            )
        subscribed = per_phase["subscribe"]["projection"]
        observed.append(
            self._fact(
                subscribed, "subscribed", "notify", "subscribed", "notify:subscribed"
            )
        )
        self._assert_fact(subscribed, "subscribed", "notifyMode", mode)
        self._assert_fact(value["projection"], "notified", "notifyMode", mode)
        if self._count(value["projection"], "notified", "notifyTotal") < 1:
            raise RuntimeError(
                "the App reported no notification value before the cycle"
            )
        self._require_notify_value(value, "notify-value", self._subscription["value"])
        observed.append("notify:value-matched")
        # The `away` phase exists to put the App in the background and to fail if it is not
        # there, so a passing phase is exactly the fact this observation states — but only if
        # the receipt shows the window was actually held. A driver that quietly stopped
        # holding it would otherwise pass this scene on the strength of its status alone.
        self._require_dwell(away)
        observed.append("notify:backgrounded")
        resumed = back["projection"]
        observed.append(
            self._fact(resumed, "resumed", "link", "connected", "notify:resumed")
        )
        self._assert_fact(resumed, "resumed", "notify", "subscribed")
        self._assert_fact(resumed, "resumed", "notifyMode", mode)
        self._assert_fact(resumed, "resumed", "failure", "none")
        # Two values total: the one before the cycle and the one the host emitted while the
        # App was away. Fewer means the background window lost it.
        if self._count(resumed, "drained", "notifyTotal") < 2:
            raise RuntimeError(
                "the value emitted while the App was away never arrived; the subscription "
                "did not outlive the background window"
            )
        self._assert_fact(resumed, "drained", "notifyMode", mode)
        self._assert_fact(resumed, "drained", "failure", "none")
        self._require_notify_value(back, "drained-value", self._subscription["value"])
        self._require_ledger(back, BACKGROUND_LEDGER)
        pull_count = sum(
            1
            for _, action, outcome, _ in self._ledger_entries(back)
            if action == "notify-pull" and outcome == "succeeded"
        )
        if pull_count != 2:
            raise RuntimeError(
                f"the background scene must record exactly 2 succeeded notify-pull actions: {pull_count}"
            )
        observed.append("notify:value-after-resume")
        observed.append(self._fact(resumed, "closed", "state", "closed", "closed"))
        return self._require_trace(observed)

    @staticmethod
    def _require_dwell(result: dict[str, Any]) -> None:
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
                raise RuntimeError(
                    f"the background window was not sampled: {observed!r}"
                )
            if (
                type(window) not in (int, float)
                or float(match.group(1)) + 0.05 < window
            ):
                raise RuntimeError(
                    "the App was away "
                    f"{match.group(1)}s of the declared {window}s background window"
                )
            return
        raise RuntimeError("the plan carried no background window")

    def _subscription_observations(
        self, per_phase: dict[str, dict[str, Any]]
    ) -> list[str]:
        subscribe = per_phase["subscribe"]
        collect = per_phase["collect"]
        first = subscribe["projection"]
        last = collect["projection"]
        assert self._subscription is not None
        mode = self._subscription["mode"]
        observed = [
            self._no_session(first),
            self._fact(first, "started", "state", "started", "started"),
            self._fact(first, "scanning", "scan", "running", "scan:running"),
        ]
        self._assert_fact(first, "scanning", "failure", "none")
        observed.extend(
            [
                self._advertisement(subscribe),
                self._fact(first, "stopped", "scan", "stopped", "scan:stopped"),
                self._fact(first, "linked", "link", "connected", "link:connected"),
                self._fact(first, "topology", "gatt", "ready", "gatt:ready"),
            ]
        )
        self._assert_fact(first, "topology", "gattMatch", "one")
        properties = self._value(first, "topology", "gattProps").split(",")
        capability = "indicate" if mode == "indication" else "notify"
        if capability not in properties:
            raise RuntimeError(
                f"the declared characteristic reports {properties}; this scene requires "
                f"{capability!r}"
            )
        observed.append(
            self._fact(first, "subscribed", "notify", "subscribed", "notify:subscribed")
        )
        self._assert_fact(first, "subscribed", "notifyMode", mode)
        self._assert_fact(last, "notified", "notifyMode", mode)
        if self._count(last, "notified", "notifyTotal") < 1:
            raise RuntimeError("the App reported no notification value")
        self._require_notify_value(collect, "notify-value", self._subscription["value"])
        observed.append("notify:value-matched")
        self._require_ledger(collect, SUBSCRIPTION_LEDGER)
        observed.append("notify:disabled")
        observed.append(self._fact(last, "ended", "notify", "ended", "notify:ended"))
        observed.append(self._fact(last, "closed", "state", "closed", "closed"))
        return self._require_trace(observed)

    def _disconnect_observations(
        self, per_phase: dict[str, dict[str, Any]]
    ) -> list[str]:
        """An end this App submitted, and the lane it took with it.

        The scene has to prove the link and its subscription were real before the end can mean
        anything, so a read and an emitted value come first. What it then asserts cannot be
        read off any single screen: the end names the operator, the subscription is retired
        rather than left claiming `subscribed` on a dead link, no further value is counted
        across the end, and all four facts still hold after the quiet window. The App's own
        ledger is the second witness and is what distinguishes this scene from a peer's end.
        """
        opened = per_phase["open"]
        value = per_phase["value"]
        severed = per_phase["sever"]
        subscription = self._subscription
        gatt = self._gatt
        if subscription is None or gatt is None:
            raise RuntimeError("the disconnect scene needs its declared targets")
        characteristic = gatt["uuid"]
        observed, properties = self._live_facts(opened)
        if "read" not in properties:
            raise RuntimeError(
                f"the declared {characteristic} is not readable: {properties}"
            )
        self._value_read(opened, "disconnect-initial", characteristic)
        observed.append("read:initial")
        self._assert_fact(opened["projection"], "subscribed", "notify", "subscribed")
        self._assert_fact(
            opened["projection"], "subscribed", "notifyMode", subscription["mode"]
        )
        observed.append("notify:subscribed")

        self._assert_fact(
            value["projection"], "notified", "notifyMode", subscription["mode"]
        )
        delivered = self._count(value["projection"], "notified", "notifyTotal")
        if delivered < 1:
            raise RuntimeError("the App reported no notification value")
        self._require_notify_value(value, "notify-value", subscription["value"])
        observed.append("notify:value-matched")

        projection = severed["projection"]
        self._assert_fact(projection, "severed", "link", "disconnected")
        self._assert_fact(projection, "severed", "linkEnd", "requested")
        self._assert_fact(projection, "severed", "failure", "none")
        observed.append("link:end-requested")
        # A subscription cannot outlive the link that carries it. A phase still claiming
        # `subscribed` here is the App promising delivery over a link it just reported dead.
        observed.append(
            self._fact(projection, "severed", "notify", "ended", "notify:ended")
        )
        after = self._count(projection, "severed", "notifyTotal")
        if after != delivered:
            raise RuntimeError(
                f"the App counted a value across its own end: {delivered} -> {after}"
            )

        silent = severed["projection"]
        self._assert_fact(silent, "silent", "link", "disconnected")
        self._assert_fact(silent, "silent", "linkEnd", "requested")
        self._assert_fact(silent, "silent", "notify", "ended")
        self._assert_fact(silent, "silent", "failure", "none")
        if self._count(silent, "silent", "notifyTotal") != delivered:
            raise RuntimeError("the App counted a value during the quiet window")
        self._require_quiet_step(severed)
        observed.append("link:silent")

        self._require_withdrawn_controls(severed)
        observed.append("controls:withdrawn")

        self._require_ledger(severed, DISCONNECT_LEDGER)
        observed.append(self._fact(silent, "closed", "state", "closed", "closed"))
        return self._require_trace(observed)

    def _descriptor_io_observations(
        self, per_phase: dict[str, dict[str, Any]]
    ) -> list[str]:
        """The peer's own CCCD, correlated with the App's subscription in both directions.

        A subscription claim has two witnesses: the App's `notify` phase and the CCCD the peer
        stores. This scene makes them agree at every turn — disabled before, enabled after the
        enable, unchanged by a same-value write, and cleared by the disable — so an App that
        claims a subscription the peer never enabled cannot pass, and neither can a peer that
        keeps delivering after a disable the App reported.
        """
        result = per_phase[self._phases[0].name]
        subscription = self._subscription
        gatt = self._gatt
        if subscription is None or gatt is None:
            raise RuntimeError("the descriptor scene needs its declared targets")
        observed, properties = self._live_facts(result)
        if "read" not in properties:
            raise RuntimeError(
                f"the declared {gatt['uuid']} is not readable: {properties}"
            )
        mode = subscription["mode"]
        if mode not in CCC_BITS:
            raise ValueError(f"unsupported notification mode {mode!r}")
        enabled = CCC_BITS[mode].hex()
        projection = result["projection"]
        self._assert_fact(projection, "topology", "gattTarget", gatt["uuid"])
        observed.append(
            self._descriptor_fact(result, "cccd-initial", "0000", "cccd:initial")
        )
        observed.append(
            self._fact(
                projection, "subscribed", "notify", "subscribed", "notify:subscribed"
            )
        )
        self._assert_fact(projection, "subscribed", "notifyMode", mode)
        observed.append(
            self._descriptor_fact(result, "cccd-enabled", enabled, "cccd:enabled")
        )
        # The peer first, then the direct write: a disabled CCCD read *before* the write means
        # the write cannot explain a stale value.
        observed.append(
            self._fact(projection, "ended", "notify", "ended", "notify:disabled")
        )
        observed.append(
            self._descriptor_fact(result, "cccd-cleared", "0000", "cccd:cleared")
        )
        # Both Apple and Android backends forbid direct CCCD writes (`not_supported`),
        # requiring the dedicated subscription API so local/peer CCCD state cannot desync.
        answered = self._value(projection, "cccd-written", "descriptorWrite")
        if answered != "unsupported":
            raise RuntimeError(
                f"direct CCCD write must be refused as unsupported, got {answered!r}"
            )
        failure = self._value(projection, "cccd-written", "failure")
        if not is_not_supported(failure):
            raise RuntimeError(
                "the descriptor write says unsupported but its failure is "
                f"{failure!r}; only the platform's own refusal may end it that way"
            )
        observed.append("cccd:write-answered")
        observed.append(
            self._descriptor_fact(result, "cccd-unchanged", "0000", "cccd:unchanged")
        )
        observed.append(
            self._descriptor_fact(
                result, "cud-initial", gatt["cud_initial_hex"], "cud:initial"
            )
        )
        cud_write = self._value(projection, "cud-written", "descriptorWrite")
        if cud_write != "done":
            raise RuntimeError(
                f"writable CUD (0x2901) descriptor write must settle done, got {cud_write!r}"
            )
        cud_failure = self._value(projection, "cud-written", "failure")
        if cud_failure != "none":
            raise RuntimeError(
                f"writable CUD (0x2901) descriptor write reported unexpected failure: {cud_failure!r}"
            )
        observed.append("cud:written")
        written_hex = gatt["cud_write"].encode("utf-8").hex()
        observed.append(
            self._descriptor_fact(result, "cud-readback", written_hex, "cud:readback")
        )
        read_counts = [
            self._count(projection, name, "descriptorReadTotal")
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
        self._require_descriptor_io_ledger(result)
        observed.append(self._fact(projection, "closed", "state", "closed", "closed"))
        return self._require_trace(observed)

    def _inventory_adopt_observations(
        self, per_phase: dict[str, dict[str, Any]]
    ) -> list[str]:
        """Connected inventory + key adopt + platform-identity adopt + no-scan reconnect."""
        opened = per_phase["open"]
        reconnected = per_phase["reconnect"]
        projection = opened["projection"]
        observed = [
            self._no_session(projection),
            self._fact(projection, "started", "state", "started", "started"),
            self._fact(projection, "scanning", "scan", "running", "scan:running"),
            self._advertisement(opened),
            self._fact(projection, "stopped", "scan", "stopped", "scan:stopped"),
            self._fact(projection, "linked", "link", "connected", "link:connected"),
        ]
        self._assert_fact(projection, "linked", "failure", "none")
        listed = self._value(projection, "devices", "devices")
        if listed != "done":
            raise RuntimeError(f"the connected inventory did not settle: {listed!r}")
        self._assert_fact(projection, "devices", "failure", "none")
        count = self._value(projection, "devices", "devicesCount")
        if not count.isdigit() or int(count) < 1:
            raise RuntimeError(
                f"the connected inventory returned no usable entries: {count!r}"
            )
        observed.append("devices:listed")
        peer = self._value(projection, "devices", "devicesPeer")
        if peer != "yes":
            raise RuntimeError(
                "the connected inventory does not contain the peer this run is linked to: "
                f"{peer!r}"
            )
        observed.append("devices:peer-connected")

        adopt_answer = self._value(projection, "adopt", "adopt")
        if adopt_answer != "done":
            raise RuntimeError(
                f"the adopt submission did not succeed: {adopt_answer!r}"
            )
        self._assert_fact(projection, "adopt", "failure", "none")
        self._assert_fact(projection, "adopt", "link", "connected")
        observed.append("adopt:answered")

        platform_answer = self._value(projection, "platformAdopt", "platformAdopt")
        if platform_answer != "done":
            raise RuntimeError(
                f"the platform adopt did not settle cleanly: {platform_answer!r}"
            )
        self._assert_fact(projection, "platformAdopt", "failure", "none")
        matches = self._value(projection, "platformAdopt", "platformAdoptMatches")
        if matches != "yes":
            raise RuntimeError(
                "the platform identity resolved a capability that does not name the live "
                f"link's peer: {matches!r}"
            )
        self._assert_fact(projection, "platformAdopt", "link", "connected")
        observed.append("adopt:platform-answered")

        for kind in ("bonded", "companion"):
            if self._value(projection, kind, "devicesKind") != kind:
                raise RuntimeError(
                    f"the {kind} reading answers a different inventory: "
                    f"{self._value(projection, kind, 'devicesKind')!r}"
                )
            answer = self._value(projection, kind, "devices")
            if self.platform_name == "android" and answer != "done":
                raise RuntimeError(
                    f"Android must support {kind} inventory query, got {answer!r}"
                )
            if self.platform_name == "ios" and answer != "unsupported":
                raise RuntimeError(
                    f"iOS must refuse {kind} inventory query as unsupported, got {answer!r}"
                )
            if answer == "done":
                self._assert_fact(projection, kind, "failure", "none")
                count = self._value(projection, kind, "devicesCount")
                if not count.isdigit():
                    raise RuntimeError(
                        f"the {kind} inventory reported no usable count: {count!r}"
                    )
            elif answer == "unsupported":
                failure = self._value(projection, kind, "failure")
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

        self._assert_fact(projection, "disconnected", "link", "disconnected")
        self._assert_fact(projection, "disconnected", "linkEnd", "requested")
        observed.append("link:disconnected")

        reconnected_proj = reconnected["projection"]
        self._assert_fact(reconnected_proj, "reconnected", "link", "connected")
        self._assert_fact(reconnected_proj, "reconnected", "linkEnd", "none")
        self._assert_fact(reconnected_proj, "reconnected", "failure", "none")
        observed.append("link:reconnected-no-scan")

        self._require_inventory_adopt_ledger(reconnected)
        observed.append(
            self._fact(reconnected_proj, "closed", "state", "closed", "closed")
        )
        return self._require_trace(observed)

    def _require_inventory_adopt_ledger(self, result: dict[str, Any]) -> None:
        """Connected inventory + adopt + platform adopt + bonded/companion + disconnect + reconnect."""
        entries = self._require_complete_ledger(result)
        names = _collapse([(action, outcome) for _, action, outcome, _ in entries])
        prefix = [
            "start",
            "begin-scan",
            "scan-start-wait",
            "scan-pull",
            "scan-stop",
            "connect",
            "connect-wait",
            "devices-query",
            "devices-query-wait",
            "adopt",
            "adopt-platform",
            "adopt-platform-wait",
        ]
        suffix = [
            "disconnect",
            "disconnect-wait",
            "connect",
            "connect-wait",
            "close",
        ]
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

    def _auto_connect_observations(
        self, per_phase: dict[str, dict[str, Any]]
    ) -> list[str]:
        """A standing connect request answered by linking once the withdrawn peer returns.

        Both Android and Apple CoreBluetooth natively support standing auto-connect, so
        both platforms must link once advertising resumes; `unsupported` is no longer accepted.
        """
        opened = per_phase["open"]
        armed = per_phase["arm"]
        settled = per_phase["settle"]
        projection = opened["projection"]
        observed = [
            self._no_session(projection),
            self._fact(projection, "started", "state", "started", "started"),
            self._fact(projection, "scanning", "scan", "running", "scan:running"),
        ]
        self._assert_fact(projection, "scanning", "failure", "none")
        observed.extend(
            [
                self._advertisement(opened),
                self._fact(projection, "stopped", "scan", "stopped", "scan:stopped"),
                # The host's own act: the fixture withdrew advertising and proved it on the
                # controller. The App was told nothing, so this fact is not the App's to claim.
                "peer:withdrawn",
            ]
        )
        arm_proj = armed["projection"]
        self._assert_fact(arm_proj, "submitted", "auto", "pending")
        self._assert_fact(arm_proj, "submitted", "link", "connecting")
        self._assert_fact(arm_proj, "submitted", "failure", "none")
        self._require_ledger(settled, AUTO_CONNECT_LEDGER)
        answer = self._value(settled["projection"], "auto", "auto")
        if answer != "done":
            raise RuntimeError(
                "the standing connect request did not link once the peer returned: "
                f"auto={answer!r}"
            )
        self._assert_fact(settled["projection"], "auto", "link", "connected")
        self._assert_fact(settled["projection"], "auto", "linkEnd", "none")
        self._assert_fact(settled["projection"], "auto", "failure", "none")
        observed.append("auto:connected")
        observed.append(
            self._fact(settled["projection"], "closed", "state", "closed", "closed")
        )
        return self._require_trace(observed)

    def _descriptor_fact(
        self, result: dict[str, Any], read: str, expected: str, observation: str
    ) -> str:
        """One descriptor reading that must be the peer's own bytes.

        A missing terminal is refused separately from a wrong value: "the read never settled"
        and "the peer said something else" are different failures, and a scene that merged
        them would report the wrong cause.
        """
        projection = result["projection"]
        terminal = self._value(projection, read, "descriptor")
        if terminal != "done":
            raise RuntimeError(
                f"the {read} reading has no descriptor value; its terminal is {terminal!r}"
            )
        self._assert_fact(projection, read, "descriptorValue", expected)
        return observation

    def _live_facts(self, opened: dict[str, Any]) -> tuple[list[str], list[str]]:
        """The facts every managed scene observes before it acts, plus the target's properties.

        A scene has to reach the peer the same way each time: one manual scan that matched the
        declared fixture, one link, one discovery, one target resolved by identity. Returning
        the capabilities lets each scene require the property its own command needs instead of
        assuming the topology.
        """
        projection = opened["projection"]
        observed = [
            self._no_session(projection),
            self._fact(projection, "started", "state", "started", "started"),
            self._fact(projection, "scanning", "scan", "running", "scan:running"),
            self._advertisement(opened),
            self._fact(projection, "stopped", "scan", "stopped", "scan:stopped"),
            self._fact(projection, "linked", "link", "connected", "link:connected"),
            self._fact(projection, "topology", "gatt", "ready", "gatt:ready"),
        ]
        self._assert_fact(projection, "topology", "gattMatch", "one")
        return observed, self._value(projection, "topology", "gattProps").split(",")

    def _io_observations(self, per_phase: dict[str, dict[str, Any]]) -> list[str]:
        """Read, write (with response + without response), read back both, and RSSI."""
        result = per_phase[self._phases[0].name]
        assert self._gatt is not None
        characteristic = self._gatt["uuid"]
        write_text = self._gatt["write"]
        write_nr_text = self._gatt["write_no_response"]
        # The peer's own declared capabilities decide what the scene may attempt.
        observed, properties = self._live_facts(result)
        if "read" not in properties:
            raise RuntimeError(
                f"the declared {characteristic} is not readable: {properties}"
            )
        if "write" not in properties or "writeNoResponse" not in properties:
            raise RuntimeError(
                f"the declared {characteristic} must support both write and writeNoResponse: "
                f"{properties}"
            )
        initial = self._value_read(result, "io-initial", characteristic)
        observed.append("io:read-initial")
        receipt = f"{characteristic}: wrote {len(write_text)} bytes (withResponse)"
        written = self._reading(result, "io-written")
        if written.casefold() != receipt.casefold():
            raise RuntimeError(
                f"the write receipt names something else: {written!r} != {receipt!r}"
            )
        observed.append("io:written")
        readback = self._value_read(result, "io-readback", characteristic)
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
        nr_receipt = (
            f"{characteristic}: wrote {len(write_nr_text)} bytes (withoutResponse)"
        )
        written_nr = self._reading(result, "io-written-nr")
        if written_nr.casefold() != nr_receipt.casefold():
            raise RuntimeError(
                "the write-without-response receipt names something else: "
                f"{written_nr!r} != {nr_receipt!r}"
            )
        observed.append("io:written-no-response")
        readback_nr = self._value_read(result, "io-readback-nr", characteristic)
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
        rssi = self._reading(result, "io-rssi")
        reading = re.fullmatch(r"(-?[0-9]{1,4}) dBm", rssi)
        if reading is None:
            raise RuntimeError(f"the RSSI outcome is not a reading: {rssi!r}")
        rssi_dbm = int(reading.group(1))
        if not (-127 <= rssi_dbm < 0):
            raise RuntimeError(
                f"a connected RSSI must be within -127..-1 dBm: {rssi!r}"
            )
        observed.append("rssi:observed")
        self._require_ledger(result, IO_LEDGER)
        observed.append(
            self._fact(result["projection"], "closed", "state", "closed", "closed")
        )
        return self._require_trace(observed)

    def _cancellation_observations(
        self, per_phase: dict[str, dict[str, Any]]
    ) -> list[str]:
        """A queued read cancelled behind a peer-held one, then the lane recovering.

        The peer is what makes this deterministic: the host proves the firmware is holding
        the first read before the second is submitted, so the second is genuinely *queued*.
        Every claim below is the App's own publication — a cancel request is not a cancel
        result, and the hold itself proves nothing about the App.
        """
        opened = per_phase["open"]
        hold = per_phase["hold"]
        queue = per_phase["queue"]
        settle = per_phase["settle"]
        assert self._gatt is not None
        characteristic = self._gatt["uuid"]
        observed, properties = self._live_facts(opened)
        if "read" not in properties:
            raise RuntimeError(
                f"the declared {characteristic} is not readable: {properties}"
            )
        held = hold["projection"]
        self._assert_fact(held, "held", "gattRead", "waiting")
        self._assert_fact(held, "held", "gattReads", "1")
        observed.append("read:held")

        queued = queue["projection"]
        self._assert_fact(queued, "queued", "gattReads", "2")
        observed.append("read:queued")
        self._assert_fact(queued, "cancelled", "gattRead", "cancelled")
        # The held read is still outstanding: the cancel retired the queued one only.
        self._assert_fact(queued, "cancelled", "gattReads", "1")
        cancel_text = self._reading(queue, "cancel").strip()
        if "bleng.cancelled" not in cancel_text:
            raise RuntimeError(
                f"the cancelled read did not report bleng.cancelled: {cancel_text!r}"
            )
        observed.append("cancel:queued-accepted")

        last = settle["projection"]
        self._assert_fact(last, "completed", "gattRead", "done")
        self._assert_fact(last, "completed", "gattReads", "0")
        completed_val = self._value_read(settle, "completed-value", characteristic)
        observed.append("read:active-completed")
        # The recovery read is its own settled read: the count is what says so, because the
        # App still shows the completed read's rendering until the new one overwrites it.
        self._assert_fact(last, "recovered", "gattReadTotal", "3")
        self._assert_fact(last, "recovered", "gattRead", "done")
        recovered_val = self._value_read(settle, "recovered-value", characteristic)
        if recovered_val != completed_val:
            raise RuntimeError(
                "recovery read after cancellation returned different bytes: "
                f"{completed_val!r} -> {recovered_val!r}"
            )
        observed.append("read:recovered")

        # The ledger is cumulative for the whole run, so it is checked once, at the end;
        # it is also the only record that names the cancelled wait as the failure it was.
        self._require_cancellation_ledger(settle)
        observed.append(self._fact(last, "closed", "state", "closed", "closed"))
        return self._require_trace(observed)

    def _write_reject_observations(
        self, per_phase: dict[str, dict[str, Any]]
    ) -> list[str]:
        """A write the peer refuses inside the firmware, then the same write succeeding.

        A refusal proves nothing by itself, so the stored value is read again and must
        equal what the peer reported before the write; only then is the same request
        repeated without a hold, and its read-back must be exactly what was written. The
        refusal is the *peer's* answer: the App's failed wait has to name the ATT status
        the firmware contract declares, not a local timeout.
        """
        opened = per_phase["open"]
        dispatch = per_phase["dispatch"]
        settle = per_phase["settle"]
        assert self._gatt is not None
        characteristic = self._gatt["uuid"]
        payload = self._gatt["write"].encode("ascii")
        observed, properties = self._live_facts(opened)
        if "read" not in properties:
            raise RuntimeError(
                f"the declared {characteristic} is not readable: {properties}"
            )
        if "write" not in properties:
            raise RuntimeError(
                f"the declared {characteristic} does not support write-with-response: {properties}"
            )
        initial = self._value_read(opened, "initial-value", characteristic)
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
        dispatched = self._require_complete_ledger(dispatch)
        accepted = [(action, outcome) for _, action, outcome, _ in dispatched[-2:]]
        if accepted != [("gatt-write", "succeeded"), ("gatt-write-wait", "pending")]:
            raise RuntimeError(
                "the App did not record an accepted write whose wait is outstanding: "
                f"{accepted}"
            )
        observed.append("write:held")

        rejection = self._reading(settle, "rejection")
        if att_status_token(rejection) != str(REJECT_ATT_RESULT):
            raise RuntimeError(
                "the refusal does not name the peer's ATT status "
                f"{REJECT_ATT_RESULT}: {rejection!r}"
            )
        identity = self._value(settle["projection"], "rejected", "failure")
        if att_status_token(identity) != str(REJECT_ATT_RESULT):
            raise RuntimeError(
                "the projection's failure identity is not the peer's refusal: "
                f"{identity!r}"
            )
        observed.append("write:rejected")

        unchanged = self._value_read(settle, "unchanged", characteristic)
        if unchanged != initial:
            raise RuntimeError(
                "the peer changed its value after refusing the write: "
                f"{initial!r} -> {unchanged!r}"
            )
        observed.append("value:unchanged")

        receipt = f"{characteristic}: wrote {len(payload)} bytes (withResponse)"
        recovered = self._reading(settle, "recovered")
        if recovered.casefold() != receipt.casefold():
            raise RuntimeError(
                f"the recovered write's receipt is not this scene's: {recovered!r} "
                f"!= {receipt!r}"
            )
        observed.append("write:recovered")

        stored = self._value_read(settle, "stored", characteristic)
        if stored != render_gatt_value(payload):
            raise RuntimeError(
                f"the peer reports {stored!r} after a successful write of "
                f"{render_gatt_value(payload)!r}"
            )
        observed.append("value:stored")

        self._require_write_reject_ledger(settle, dispatched)
        observed.append(
            self._fact(settle["projection"], "closed", "state", "closed", "closed")
        )
        return self._require_trace(observed)

    def _recovery_observations(self, per_phase: dict[str, dict[str, Any]]) -> list[str]:
        """N peer-initiated ends on one owner: every cycle repeats the whole preamble.

        Only the first cycle opens the session; each later one re-enters the same App, so a
        stale session, a resurrected capability or an owner that quietly needed replacing
        shows up as a cycle that cannot reach its own read. The read is attributed by the
        settled count, because the previous cycle's rendering is still on screen.
        """
        cycles = self._scene.cycles
        if type(cycles) is not int:
            raise ValueError("a repeating scene must declare its cycle count")
        first = per_phase[self._phases[0].name]
        assert self._gatt is not None
        characteristic = self._gatt["uuid"]
        # The scene's vocabulary is per cycle, so only the session's own two facts are
        # generic here; each cycle's preamble is checked in the cycle that produced it.
        projection = first["projection"]
        observed = [
            self._no_session(projection),
            self._fact(projection, "started", "state", "started", "started"),
        ]
        first_cycle_value: str | None = None
        for index in range(cycles):
            scan = per_phase[f"scan:{index}"]
            frame = scan["projection"]
            self._assert_fact(frame, "scanning", "scan", "running")
            self._assert_fact(frame, "scanning", "failure", "none")
            self._assert_fact(frame, "stopped", "scan", "stopped")
            # The advertisement this cycle matched has to name the declared peer: the pull
            # loop accepts any rendering, and a neighbour would make the cycle meaningless.
            self._advertisement(scan)
            observed.append(f"cycle:{index}:scan")

            self._assert_fact(frame, "linked", "link", "connected")
            self._assert_fact(frame, "topology", "gatt", "ready")
            self._assert_fact(frame, "topology", "gattMatch", "one")
            properties = self._value(frame, "topology", "gattProps").split(",")
            if "read" not in properties:
                raise RuntimeError(
                    f"the declared {characteristic} is not readable: {properties}"
                )
            # This cycle's own read: a scan is a run in the App, so its read lane starts at
            # zero and the value on screen is this cycle's first settled read.
            served = scan["projection"]
            self._assert_fact(served, f"cycle-{index}-served", "gattReadTotal", "1")
            self._assert_fact(served, f"cycle-{index}-served", "gattRead", "done")
            cycle_initial = self._value_read(
                scan, f"cycle-{index}-value", characteristic
            )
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
            announce_phase = per_phase[f"announce:{index}"]
            announced = announce_phase["projection"]
            self._assert_fact(
                announced, f"cycle-{index}-announced", "link", "disconnected"
            )
            self._assert_fact(
                announced, f"cycle-{index}-announced", "linkEnd", "unrequested"
            )
            settled = self._value(announced, f"cycle-{index}-announced", "failure")
            if settled == "unknown":
                raise RuntimeError(
                    f"cycle {index} announced end carries an unreadable failure identity"
                )
            observed.append(f"cycle:{index}:announced")
            if index == 0:
                after = self._reading(announce_phase, "cycle-0-after")
                if (
                    self._value_read(announce_phase, "cycle-0-after", characteristic)
                    != cycle_initial
                ):
                    raise RuntimeError(
                        f"a value appeared after the link ended: {cycle_initial!r} -> {after!r}"
                    )
                self._assert_fact(announced, "cycle-0-silent", "link", "disconnected")
                self._assert_fact(announced, "cycle-0-silent", "linkEnd", "unrequested")
                if self._value(announced, "cycle-0-silent", "failure") != settled:
                    raise RuntimeError(
                        "the App changed its own account during the quiet window: "
                        f"{settled!r} -> {self._value(announced, 'cycle-0-silent', 'failure')!r}"
                    )
                self._require_quiet_step(announce_phase)
                observed.append("cycle:0:silent")
                self._require_withdrawn_controls(announce_phase)
                observed.append("cycle:0:controls-withdrawn")
            else:
                self._require_withdrawn_controls(announce_phase)

            # Validate this cycle's own ledger snapshot so no earlier cycle in `recovery` or
            # `recovery-ten` can be silently evicted from the 32-entry window without checking.
            cycle_entries = self._ledger_entries(announce_phase)
            cycle_failed = [
                action
                for _, action, outcome, _ in cycle_entries
                if outcome != "succeeded"
            ]
            if cycle_failed:
                raise RuntimeError(
                    f"the App recorded a failed action during recovery cycle {index}: {cycle_failed}"
                )
            if any(action == "disconnect" for _, action, _, _ in cycle_entries):
                raise RuntimeError(
                    f"recovery cycle {index} must not record an operator disconnect command"
                )
            cycle_names = _collapse(
                [(action, outcome) for _, action, outcome, _ in cycle_entries]
            )
            cycle_starts = [
                pos for pos, name in enumerate(cycle_names) if name == "begin-scan"
            ]
            if not cycle_starts:
                raise RuntimeError(
                    f"recovery cycle {index} record carries no scan in its visible window"
                )
            expected_tail = (
                _RECOVERY_LAST_CYCLE_LEDGER
                if index == cycles - 1
                else _RECOVERY_CYCLE_LEDGER
            )
            cycle_tail = tuple(cycle_names[cycle_starts[-1] :])
            if cycle_tail != expected_tail:
                raise RuntimeError(
                    f"recovery cycle {index} record is not a complete cycle: "
                    f"{cycle_tail} != {list(expected_tail)}"
                )

        observed.append(
            self._fact(
                per_phase[f"announce:{cycles - 1}"]["projection"],
                "closed",
                "state",
                "closed",
                "closed",
            )
        )
        return self._require_trace(observed)

    def _require_quiet_step(self, result: dict[str, Any]) -> None:
        """The quiet window is a temporal claim: verify ok, declared window, and held duration."""
        for step in (result.get("receipt") or {}).get("steps") or []:
            planned = step.get("step") or {}
            if planned.get("op") == "still" and planned.get("id") == "run-status":
                if step.get("ok") is False:
                    raise RuntimeError("the quiet window step did not pass")
                declared = planned.get("for")
                if (
                    type(declared) not in (int, float)
                    or declared < PASSIVE_SILENCE_SECONDS
                ):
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

    def _require_withdrawn_controls(self, result: dict[str, Any]) -> None:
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

    def _ccc_enable_observations(
        self, per_phase: dict[str, dict[str, Any]]
    ) -> list[str]:
        """A refused subscription enable, then a retry that establishes and delivers.

        The refusal is the peer's answer to the CCC write, so the App must end that attempt as
        a *failed* subscription — never `subscribed`. An established subscription alone is not
        proof the lane works, so the host emits a value afterwards and the App's own pull has
        to return it.
        """
        opened = per_phase["open"]
        enable = per_phase["enable"]
        settle = per_phase["settle"]
        collect = per_phase["collect"]
        assert self._subscription is not None
        mode = self._subscription["mode"]
        observed, properties = self._live_facts(opened)
        capability = "indicate" if mode == "indication" else "notify"
        if capability not in properties:
            raise RuntimeError(
                f"the declared characteristic reports {properties}; this scene requires "
                f"{capability!r}"
            )

        # The App accepted the submission and its wait is outstanding: that is the ledger's
        # fact, below. The status must merely show that a notify state exists — requiring the
        # transient `enabling` here turned the scene into a race against the device's own
        # automation channel (2026-11-26: a 120.6 s press settled the read past that state,
        # and the scene failed while its real fact was intact).
        held = enable["projection"]
        if self._value(held, "held", "notify") == "none":
            raise RuntimeError(
                "the App published no notify state after the enable, so its handler did not run"
            )
        entries = self._ledger_entries(enable)
        tail = [(action, outcome) for _, action, outcome, _ in entries][-2:]
        if tail != [("notify-enable", "succeeded"), ("notify-enable-wait", "pending")]:
            raise RuntimeError(
                "the App did not record an accepted enable whose wait is outstanding: "
                f"{tail}"
            )
        observed.append("notify:held")

        rejected = settle["projection"]
        self._assert_fact(rejected, "rejected", "notify", "failed")
        identity = self._value(rejected, "rejected", "failure")
        if att_status_token(identity) != str(REJECT_ATT_RESULT):
            raise RuntimeError(
                "the refused subscription did not report the peer's ATT status "
                f"{REJECT_ATT_RESULT}: {identity!r}"
            )
        observed.append("notify:rejected")
        self._assert_fact(rejected, "recovered", "notify", "subscribed")
        self._assert_fact(rejected, "recovered", "notifyMode", mode)
        self._assert_fact(rejected, "recovered", "failure", "none")
        observed.append("notify:recovered")

        notified = collect["projection"]
        self._assert_fact(notified, "notified", "notifyMode", mode)
        if self._count(notified, "notified", "notifyTotal") < 1:
            raise RuntimeError("the App reported no notification value")
        self._require_notify_value(collect, "notify-value", self._subscription["value"])
        observed.append("notify:value-matched")
        self._require_ccc_enable_ledger(collect)
        observed.append("notify:disabled")
        observed.append(
            self._fact(
                collect["projection"], "ended", "notify", "ended", "notify:ended"
            )
        )
        observed.append(
            self._fact(collect["projection"], "closed", "state", "closed", "closed")
        )
        return self._require_trace(observed)

    def _connect_failure_observations(
        self, per_phase: dict[str, dict[str, Any]]
    ) -> list[str]:
        """A connect the peer could not answer, reported as a failure rather than a link.

        Three facts no plan step can express as a value: the App's own record has exactly one
        failed action and it is the connect's wait, the projection carries the same failure
        identity that record does, and neither a link nor an end is invented. The quiet
        window then holds all of it — a late `connected` or a rewritten failure breaks one.
        """
        opened = per_phase["open"]
        attempted = per_phase["attempt"]
        projection = opened["projection"]
        observed = [
            self._no_session(projection),
            self._fact(projection, "started", "state", "started", "started"),
            self._fact(projection, "scanning", "scan", "running", "scan:running"),
        ]
        self._assert_fact(projection, "scanning", "failure", "none")
        observed.extend(
            [
                self._advertisement(opened),
                self._fact(projection, "stopped", "scan", "stopped", "scan:stopped"),
                # The host's own act: the driver record states it, and the App was told nothing.
                "peer:withdrawn",
            ]
        )
        refused = attempted["projection"]
        entries = self._require_complete_ledger(attempted)
        self._require_connect_failure_ledger(entries)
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
        self._assert_fact(refused, "refused", "failure", identity)
        observed.append("connect:refused")

        # Nothing began, so nothing ended: `linkEnd` must stay `none`, not be attributed to a
        # peer or an operator. A scene that only checked `link` would accept a failure that
        # also invented an end.
        self._assert_fact(refused, "refused", "link", "none")
        self._assert_fact(refused, "refused", "linkEnd", "none")
        observed.append("link:absent")

        silent = attempted["projection"]
        self._assert_fact(silent, "silent", "link", "none")
        self._assert_fact(silent, "silent", "linkEnd", "none")
        if self._value(silent, "silent", "failure") != identity:
            raise RuntimeError(
                "the App changed its own account of the failure during the quiet window: "
                f"{identity!r} -> {self._value(silent, 'silent', 'failure')!r}"
            )
        self._require_quiet_step(attempted)
        observed.append("link:silent")

        self._require_withdrawn_controls(attempted)
        observed.append("controls:withdrawn")

        observed.append(self._fact(silent, "closed", "state", "closed", "closed"))
        return self._require_trace(observed)

    def _cancel_connect_observations(
        self, per_phase: dict[str, dict[str, Any]]
    ) -> list[str]:
        """Cancel an in-flight connect against an absent peer, then prove no ghost link."""
        opened = per_phase["open"]
        cancelled_phase = per_phase["cancel"]
        settled = per_phase["settle"]
        projection = opened["projection"]
        observed = [
            self._no_session(projection),
            self._fact(projection, "started", "state", "started", "started"),
            self._fact(projection, "scanning", "scan", "running", "scan:running"),
        ]
        self._assert_fact(projection, "scanning", "failure", "none")
        observed.extend(
            [
                self._advertisement(opened),
                self._fact(projection, "stopped", "scan", "stopped", "scan:stopped"),
                "peer:withdrawn",
            ]
        )
        entries = self._require_complete_ledger(settled)
        self._require_cancel_connect_ledger(entries)
        details = [
            detail
            for _, action, outcome, detail in entries
            if action == "auto-connect-wait" and outcome == "failed"
        ]
        identity = _recorded_failure_identity(details[0])
        if identity is None or "bleng.cancelled" not in details[0]:
            raise RuntimeError(
                "the cancelled connect wait must record bleng.cancelled: "
                f"{details[0]!r}"
            )
        cancelled_proj = cancelled_phase["projection"]
        self._assert_fact(cancelled_proj, "cancelled", "failure", identity)
        observed.append("connect:cancelled")

        self._assert_fact(cancelled_proj, "cancelled", "link", "none")
        self._assert_fact(cancelled_proj, "cancelled", "linkEnd", "none")
        observed.append("link:absent")

        silent = settled["projection"]
        self._assert_fact(silent, "silent", "link", "none")
        self._assert_fact(silent, "silent", "linkEnd", "none")
        if self._value(silent, "silent", "failure") != identity:
            raise RuntimeError(
                "the App changed its own account after resuming the peer: "
                f"{identity!r} -> {self._value(silent, 'silent', 'failure')!r}"
            )
        self._require_quiet_step(settled)
        observed.append("link:silent")

        self._require_withdrawn_controls(settled)
        observed.append("controls:withdrawn")

        observed.append(self._fact(silent, "closed", "state", "closed", "closed"))
        return self._require_trace(observed)

    def _require_cancel_connect_ledger(
        self, entries: list[tuple[int, str, str, str]]
    ) -> None:
        """One accepted connect submission, one cancelled wait, one succeeded cancel."""
        names = tuple(
            _collapse([(action, outcome) for _, action, outcome, _ in entries])
        )
        if names not in CANCEL_CONNECT_LEDGERS:
            raise RuntimeError(
                "the App's recorded actions do not describe cancel-connect: "
                f"{list(names)}"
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

    def _link_facts_observations(
        self, per_phase: dict[str, dict[str, Any]]
    ) -> list[str]:
        """Link facts whose answer may legitimately be "this platform cannot do that".

        The trace records that each question *was answered*, never that all four succeeded:
        CoreBluetooth has no MTU request, no connection priority and no attribute-cache
        invalidation, so a scene that required `done` would fail on one of the two phones for
        a platform fact. What it does require is that a refusal is a refusal — the platform's
        own `not_supported` code — and never a timeout, a hang or a bare failure.
        """
        result = per_phase[self._phases[0].name]
        projection = result["projection"]
        observed = [
            self._no_session(projection),
            self._fact(projection, "started", "state", "started", "started"),
            self._fact(projection, "scanning", "scan", "running", "scan:running"),
            self._advertisement(result),
            self._fact(projection, "stopped", "scan", "stopped", "scan:stopped"),
            self._fact(projection, "linked", "link", "connected", "link:connected"),
        ]
        # A query is what every supported platform can answer; only the *limits* are portable
        # (CoreBluetooth reports no negotiated MTU at all), so they are what this asserts.
        observed.append(self._fact(projection, "mtu", "mtu", "done", "mtu:observed"))
        self._assert_fact(projection, "mtu", "mtuQueryTotal", "1")
        before = self._require_mtu_limits(self._value(projection, "mtu", "mtuWrites"))
        observed.append(
            self._require_answered(result, "mtuRequest", "mtu:request-answered")
        )
        # Re-querying after `mtu-request` must settle a fresh query (`mtuQueryTotal == 2`)
        # rather than returning stale `before` limits.
        self._assert_fact(projection, "mtuAfter", "mtu", "done")
        self._assert_fact(projection, "mtuAfter", "mtuQueryTotal", "2")
        after = self._require_mtu_limits(
            self._value(projection, "mtuAfter", "mtuWrites")
        )
        requested = self._value(projection, "mtuRequest", "mtuRequest")
        if self.platform_name == "android" and requested != "done":
            raise RuntimeError(
                f"Android must execute MTU request, got mtuRequest={requested!r}"
            )
        if self.platform_name == "ios" and requested != "unsupported":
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
                self.platform_name == "android"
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
        observed.append(self._require_answered(result, "phy", "phy:observed"))
        self._assert_fact(projection, "phy", "phyQueryTotal", "1")
        phy_ans = self._value(projection, "phy", "phy")
        phy_before = self._value(projection, "phy", "phyValue")
        observed.append(
            self._require_answered(result, "phyRequest", "phy:request-answered")
        )
        phy_req_ans = self._value(projection, "phyRequest", "phyRequest")
        observed.append(
            self._require_answered(result, "phyAfter", "phy:re-queried", field="phy")
        )
        self._assert_fact(projection, "phyAfter", "phyQueryTotal", "2")
        phy_after_ans = self._value(projection, "phyAfter", "phy")
        phy_after = self._value(projection, "phyAfter", "phyValue")
        if self.platform_name == "android":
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
        elif self.platform_name == "ios":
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
                raise RuntimeError(
                    f"PHY query reported unusable <tx>/<rx>: {phy_before!r}"
                )
            if phy_after_ans == "done" and _PHY_PAIR.fullmatch(phy_after) is None:
                raise RuntimeError(
                    f"re-queried PHY reported unusable <tx>/<rx>: {phy_after!r}"
                )
            if phy_req_ans == "unsupported" and phy_after != phy_before:
                raise RuntimeError(
                    "the platform refused the PHY request yet the reported PHY changed: "
                    f"{phy_before!r} -> {phy_after!r}"
                )
        observed.append(self._require_answered(result, "priority", "priority:answered"))
        priority_ans = self._value(projection, "priority", "priority")
        if self.platform_name == "android" and priority_ans != "done":
            raise RuntimeError(
                f"Android must execute connection priority, got priority={priority_ans!r}"
            )
        if self.platform_name == "ios" and priority_ans != "unsupported":
            raise RuntimeError(
                f"iOS must refuse connection priority as unsupported, got priority={priority_ans!r}"
            )
        observed.append(
            self._require_answered(result, "refresh", "cache:refresh-answered")
        )
        refresh_ans = self._value(projection, "refresh", "refresh")
        if self.platform_name == "android" and refresh_ans != "done":
            raise RuntimeError(
                f"Android must execute GATT cache refresh, got refresh={refresh_ans!r}"
            )
        if self.platform_name == "ios" and refresh_ans != "unsupported":
            raise RuntimeError(
                f"iOS must refuse GATT cache refresh as unsupported, got refresh={refresh_ans!r}"
            )
        assert self._gatt is not None
        characteristic = self._gatt["uuid"]
        write_payload = self._gatt["write"].encode("utf-8")
        if len(write_payload) <= 20:
            raise RuntimeError(
                f"link-facts large MTU payload must exceed 20 bytes, got {len(write_payload)}"
            )
        expected_value = render_gatt_value(write_payload)
        self._assert_fact(projection, "recovered", "gatt", "ready")
        self._assert_fact(projection, "recovered", "gattRead", "done")
        recovered_failure = self._value(projection, "recovered", "failure")
        if refresh_ans == "done":
            if recovered_failure != "none":
                raise RuntimeError(
                    f"post-refresh recovery reported an unexpected failure: {recovered_failure!r}"
                )
        elif recovered_failure != "none" and not is_not_supported(recovered_failure):
            raise RuntimeError(
                f"post-refresh recovery reported an unexpected failure: {recovered_failure!r}"
            )
        post_write = self._reading(result, "post-refresh-write")
        expected_write = (
            f"{characteristic}: wrote {len(write_payload)} bytes (withResponse)"
        )
        if post_write != expected_write:
            raise RuntimeError(
                "post-refresh large-MTU GATT write returned unexpected receipt: "
                f"{post_write!r} != {expected_write!r}"
            )
        post_read = self._value_read(result, "post-refresh-read", characteristic)
        if post_read != expected_value:
            raise RuntimeError(
                "post-refresh large-MTU GATT read returned unexpected bytes: "
                f"{post_read!r} != {expected_value!r}"
            )
        observed.append("gatt:recovered")
        observed.append("gatt:large-mtu-io")
        entries = self._require_complete_ledger(result)
        self._require_link_facts_ledger(entries)
        observed.append(self._fact(projection, "closed", "state", "closed", "closed"))
        return self._require_trace(observed)

    def _require_mtu_limits(self, writes: str) -> list[int]:
        """Both write limits, each numeric and at least the ATT default payload (20 bytes)."""
        if _MTU_LIMITS.fullmatch(writes) is None:
            raise RuntimeError(
                "the MTU query reported no usable <withResponse>/<withoutResponse>: "
                f"{writes!r}"
            )
        parts = writes.split("/")
        if len(parts) != 2 or not all(part.isdigit() for part in parts):
            raise RuntimeError(
                "the MTU query must report numeric limits for both write modes: "
                f"{writes!r}"
            )
        limits = [int(part) for part in parts]
        if min(limits) < 20:
            raise RuntimeError(
                f"the MTU query reported an unusable payload limit: {writes!r}"
            )
        return limits

    def _require_answered(
        self,
        result: dict[str, Any],
        key: str,
        observation: str,
        *,
        field: str | None = None,
    ) -> str:
        """One link fact settled, or was refused as a capability this platform lacks."""
        projection = result["projection"]
        status_key = field or key
        value = self._value(projection, key, status_key)
        failure = self._value(projection, key, "failure")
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

    def _require_link_facts_ledger(
        self, entries: list[tuple[int, str, str, str]]
    ) -> None:
        """The App's own record: one submission and one wait per fact, nothing else.

        A refused capability legitimately records a *failed* wait, so this cannot use the
        all-succeeded template. The failures are still constrained: each one names the
        platform's `not_supported` code, and no other action may fail.
        """
        names = _collapse([(action, outcome) for _, action, outcome, _ in entries])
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

    def _require_connect_failure_ledger(
        self, entries: list[tuple[int, str, str, str]]
    ) -> None:
        """The App's own record: one accepted connect submission and one failed wait.

        This is the one managed scene whose record must contain a failure, so it cannot use
        the all-succeeded template. Everything else stays strict: the failed action is the
        connect's wait and nothing else, its submission was accepted (a refused submission
        would never have been put on the wire), the record holds no other action at all, and
        it ends with the close.
        """
        names = _collapse([(action, outcome) for _, action, outcome, _ in entries])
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

    def _require_ccc_enable_ledger(self, result: dict[str, Any]) -> None:
        """One refused enable, one accepted retry, one value pulled, one disable."""
        entries = self._require_complete_ledger(result)
        failed = [
            (action, detail)
            for _, action, outcome, detail in entries
            if outcome != "succeeded"
        ]
        refused = [
            detail for action, detail in failed if action == "notify-enable-wait"
        ]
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
                "the App did not record two accepted enables: "
                f"{by_action['notify-enable']}"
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

    def _ccc_disable_observations(
        self, per_phase: dict[str, dict[str, Any]]
    ) -> list[str]:
        """A refused *disable*: the stream must still be alive, then a real disable ends it."""
        opened = per_phase["open"]
        subscribe = per_phase["subscribe"]
        value = per_phase["value"]
        hold = per_phase["hold"]
        rejected_phase = per_phase["reject"]
        probe = per_phase["probe"]
        assert self._subscription is not None
        mode = self._subscription["mode"]
        observed, properties = self._live_facts(opened)
        capability = "indicate" if mode == "indication" else "notify"
        if capability not in properties:
            raise RuntimeError(
                f"the declared characteristic reports {properties}; this scene requires "
                f"{capability!r}"
            )
        subscribed = subscribe["projection"]
        self._assert_fact(subscribed, "subscribed", "notify", "subscribed")
        self._assert_fact(subscribed, "subscribed", "notifyMode", mode)
        observed.append("notify:subscribed")

        notified = value["projection"]
        self._assert_fact(notified, "notified", "notifyMode", mode)
        if self._count(notified, "notified", "notifyTotal") < 1:
            raise RuntimeError("the App reported no notification value")
        self._require_notify_value(value, "notify-value", self._subscription["value"])
        observed.append("notify:value-matched")

        entries = self._ledger_entries(hold)
        tail = [(action, outcome) for _, action, outcome, _ in entries][-2:]
        if tail != [
            ("notify-disable", "succeeded"),
            ("notify-disable-wait", "pending"),
        ]:
            raise RuntimeError(
                "the App did not record an accepted disable whose wait is outstanding: "
                f"{tail}"
            )
        observed.append("notify:held")

        rejected = rejected_phase["projection"]
        self._assert_fact(rejected, "rejected", "notify", "unverified")
        identity = self._value(rejected, "rejected", "failure")
        if att_status_token(identity) != str(REJECT_ATT_RESULT):
            raise RuntimeError(
                "the refused disable did not report the peer's ATT status "
                f"{REJECT_ATT_RESULT}: {identity!r}"
            )
        observed.append("notify:rejected")

        branch = self._wait_any_branch(probe)
        probed = probe["projection"]
        if branch == 0:
            # The platform kept delivering: require notify=subscribed, notifyTotal >= 2, and exact bytes.
            self._assert_fact(probed, "probed", "notify", "subscribed")
            self._assert_fact(probed, "probed", "notifyMode", mode)
            if self._count(probed, "probed", "notifyTotal") < 2:
                raise RuntimeError(
                    "the probe claimed branch 0 (delivered) without incrementing notifyTotal to 2"
                )
            self._require_notify_value(
                probe, "probe-value", self._subscription["value"]
            )
        elif branch == 1:
            # The platform stopped delivering locally: the App may only say it does not know.
            self._assert_fact(probed, "probed", "notify", "unverified")
        else:
            raise RuntimeError(f"the probe reported an unknown branch {branch}")
        self._require_ccc_disable_ledger(probe, lost=branch == 1)
        observed.append("notify:probed")
        observed.append("notify:recovered")

        self._assert_fact(probed, "ended", "notify", "ended")
        observed.append("notify:ended")
        observed.append(self._fact(probed, "closed", "state", "closed", "closed"))
        return self._require_trace(observed)

    def _require_ccc_disable_ledger(
        self, result: dict[str, Any], *, lost: bool
    ) -> None:
        """One refused disable, one value, the probe, then a disable that settles."""
        entries = self._require_complete_ledger(result)
        failed = [
            (action, detail)
            for _, action, outcome, detail in entries
            if outcome != "succeeded"
        ]
        refused = [
            detail for action, detail in failed if action == "notify-disable-wait"
        ]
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
                    "the probe's failure is not an observation failure: "
                    f"{probe_detail!r}"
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
        if outcomes["notify-enable"] != ["succeeded"] or outcomes[
            "notify-enable-wait"
        ] != ["succeeded"]:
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

    def _wait_any_branch(self, result: dict[str, Any]) -> int:
        """Which condition of the scene's one disjunction held, as the driver reported it."""
        for step in (result.get("receipt") or {}).get("steps") or []:
            if (step.get("step") or {}).get("op") != "waitAny":
                continue
            reported = str((step.get("observed") or {}).get("waitAny", ""))
            if not reported.isdigit():
                raise RuntimeError("the scene receipt has no disjunction result")
            return int(reported)
        raise RuntimeError("the scene receipt has no disjunction step")

    def _require_write_reject_ledger(
        self, result: dict[str, Any], dispatched: list[tuple[int, str, str, str]]
    ) -> None:
        """The parked wait must become the sole refusal before a successful retry."""
        entries = self._require_complete_ledger(result)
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
                raise RuntimeError(
                    "the parked write wait must be the App's only failure"
                )
        detail = entries[first][3]
        if att_status_token(detail) != str(REJECT_ATT_RESULT):
            raise RuntimeError(
                "the App's failed write wait does not name the peer's ATT status "
                f"{REJECT_ATT_RESULT}: {detail!r}"
            )

    def _require_cancellation_ledger(self, result: dict[str, Any]) -> None:
        """The App's own record: three reads, the 2nd (queued) wait cancelled, one close."""
        entries = self._require_complete_ledger(result)
        # Repeats are collapsed exactly like every other scene: how many pulls a scan needs
        # is a property of the RF environment, not of the scene.
        names = _collapse([(action, outcome) for _, action, outcome, _ in entries])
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
        cancels = [
            outcome for action, outcome, _ in reads if action == "gatt-read-cancel"
        ]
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

    def _require_complete_ledger(
        self, result: dict[str, Any]
    ) -> list[tuple[int, str, str, str]]:
        """Return ledger entries and fail if any action was omitted from the bounded window."""
        omitted, entries = self._ledger_frame(result)
        if omitted:
            raise RuntimeError(
                f"the App's bounded action window dropped {omitted} action(s), so this scene's "
                "record is incomplete"
            )
        return entries

    def _require_notify_value(
        self, result: dict[str, Any], name: str, expected_hex: str
    ) -> str:
        """Verify a notification/indication reading matches the exact rendered payload bytes."""
        actual = self._reading(result, name).strip()
        expected = render_gatt_value(bytes.fromhex(expected_hex))
        if actual != expected:
            raise RuntimeError(
                f"the {name} notification payload does not match expected bytes: "
                f"{actual!r} != {expected!r}"
            )
        return actual

    def _ledger_entries(
        self, result: dict[str, Any]
    ) -> list[tuple[int, str, str, str]]:
        return self._ledger_frame(result)[1]

    def _ledger_frame(
        self, result: dict[str, Any]
    ) -> tuple[int, list[tuple[int, str, str, str]]]:
        """The App's bounded record as `(omitted, entries)`.

        `omitted` states how many actions the App's one-screen window dropped. A single-scene
        derivation needs the *whole* session, so it must not compare a suffix and call it the
        record; the recovery scene, which deliberately spans one window, reads the same frame
        and says what its suffix claim is.
        """
        text = (result.get("receipt") or {}).get("observations", {}).get("ledger")
        if type(text) is not str:
            raise RuntimeError("the scene receipt has no action ledger")
        try:
            return action_ledger.parse(text)
        except action_ledger.ActionLedgerError as error:
            raise RuntimeError(
                f"the action ledger is not this contract: {error}"
            ) from error

    @staticmethod
    def _reading(result: dict[str, Any], name: str) -> str:
        """One outcome the plan asked the App to read, as the App rendered it."""
        text = (result.get("receipt") or {}).get("observations", {}).get(name)
        if type(text) is not str or not text:
            raise RuntimeError(f"the scene receipt has no {name!r} reading")
        return text

    @classmethod
    def _value_read(cls, result: dict[str, Any], name: str, characteristic: str) -> str:
        """One characteristic's rendered bytes, decoded through the App's own codec.

        A result about another characteristic, or a receipt that is not a value at all, is
        refused here: "something was rendered" is not "this characteristic reported a
        value".
        """
        text = cls._reading(result, name)
        prefix = characteristic.casefold() + ": "
        if not text.casefold().startswith(prefix):
            raise RuntimeError(
                f"the {name} reading names another characteristic: {text!r}"
            )
        payload = text[len(prefix) :]
        if not GATT_VALUE_TEXT.fullmatch(payload):
            raise RuntimeError(f"the {name} reading is not a value rendering: {text!r}")
        return payload

    @staticmethod
    def _value(projection: dict[str, dict[str, str]], read: str, key: str) -> str:
        frame = projection.get(read)
        if type(frame) is not dict or key not in frame:
            raise RuntimeError(f"the scene receipt has no {read}.{key}")
        return str(frame[key])

    @classmethod
    def _assert_fact(
        cls,
        projection: dict[str, dict[str, str]],
        read: str,
        key: str,
        expected: str,
    ) -> None:
        value = cls._value(projection, read, key)
        if value != expected:
            raise RuntimeError(f"{read}.{key} is {value!r}, not {expected!r}")

    @classmethod
    def _fact(
        cls,
        projection: dict[str, dict[str, str]],
        read: str,
        key: str,
        expected: str,
        observation: str,
    ) -> str:
        cls._assert_fact(projection, read, key, expected)
        return observation

    @classmethod
    def _no_session(cls, projection: dict[str, dict[str, str]]) -> str:
        """The App's state before the scene starts the session it owns.

        A freshly installed App reports `idle`; a batched sequence reuses one App process,
        so the previous scene's own `close-session` leaves `closed`. Both mean the same
        thing — no run is in progress — and the next plan step starts one this scene owns.
        """
        value = cls._value(projection, "initial", "state")
        if value not in ("idle", "closed"):
            raise RuntimeError(f"initial.state is {value!r}, not idle/closed")
        return "idle"

    @staticmethod
    def _count(projection: dict[str, dict[str, str]], read: str, key: str) -> int:
        frame = projection.get(read)
        if type(frame) is not dict or not str(frame.get(key, "")).isdigit():
            raise RuntimeError(f"the scene receipt has no numeric {read}.{key}")
        return int(str(frame[key]))

    def _advertisement(self, result: dict[str, Any]) -> str:
        steps = result["receipt"]["steps"]
        for step in steps:
            if (step.get("step") or {}).get("op") != "tapUntil":
                continue
            seen = str((step.get("observed") or {}).get("scan-latest", ""))
            if "exists label=" in seen:
                name = self._expected_local_name
                if name is not None and f'name="{name}"' not in seen:
                    raise RuntimeError(
                        "the advertisement this scene matched does not name the fixture: "
                        + seen[:200]
                    )
                if "rssi=" in seen:
                    rssi_match = re.search(r"rssi=(-?[0-9]{1,4})\b", seen)
                    if rssi_match is None or not (-127 <= int(rssi_match.group(1)) < 0):
                        raise RuntimeError(
                            "the matched advertisement carries an unusable RSSI: "
                            + seen[:200]
                        )
                if "connectable=" in seen and "connectable=true" not in seen:
                    raise RuntimeError(
                        "the matched advertisement is not connectable: " + seen[:200]
                    )
                if (
                    self._service_filter is not None
                    and "services=" in seen
                    and self._service_filter.lower() not in seen.lower()
                ):
                    raise RuntimeError(
                        f"the matched advertisement does not advertise service "
                        f"{self._service_filter}: " + seen[:200]
                    )
                self._require_service_data(seen)
                self._require_manufacturer_data(seen)
                return "scan:advertisement-matched"
        raise RuntimeError("the scene never rendered an advertisement")

    def _require_service_data(self, seen: str) -> None:
        """The service-data section the profile declared, as the App rendered it."""
        if self._expected_service_data is None:
            return
        uuid, payload = self._expected_service_data
        short = uuid.lower().removeprefix("0x")
        expanded = (
            f"0000{short}-0000-1000-8000-00805f9b34fb"
            if len(short) == 4
            else uuid.lower()
        )
        expected = f"service={expanded}: {render_gatt_value(payload)}"
        if "service data=none" in seen:
            raise RuntimeError(
                "the matched advertisement carries no service data although the profile "
                "declares one: " + seen[:200]
            )
        if expected not in seen.lower():
            raise RuntimeError(
                f"the matched advertisement does not carry the profile's service data "
                f"({expected}): " + seen[:200]
            )

    def _require_manufacturer_data(self, seen: str) -> None:
        """The manufacturer-data section the profile declared, as the App rendered it."""
        if self._expected_manufacturer_data is None:
            return
        company_id, payload = self._expected_manufacturer_data
        expected = f"company={company_id}: {render_gatt_value(payload)}"
        if "manufacturer=none" in seen:
            raise RuntimeError(
                "the matched advertisement carries no manufacturer data although the profile "
                "declares one: " + seen[:200]
            )
        if expected not in seen:
            raise RuntimeError(
                f"the matched advertisement does not carry the profile's manufacturer data "
                f"({expected}): " + seen[:200]
            )

    def _require_descriptor_io_ledger(self, result: dict[str, Any]) -> None:
        """The descriptor scene's record, requiring the CCCD-write `not_supported` refusal."""
        entries = self._require_complete_ledger(result)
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
        collapsed = _collapse_retries(
            _collapse([(action, outcome) for _, action, outcome, _ in entries])
        )
        if collapsed != list(expected):
            raise RuntimeError(
                "the App's recorded actions do not describe this scene: "
                f"{collapsed} != {list(expected)}"
            )

    def _require_ledger(
        self, result: dict[str, Any], template: tuple[str, ...]
    ) -> list[str]:
        entries = self._require_complete_ledger(result)
        failed = [action for _, action, outcome, _ in entries if outcome != "succeeded"]
        if failed:
            raise RuntimeError(f"the App recorded a failed action: {failed}")
        collapsed = _collapse_retries(
            _collapse([(action, outcome) for _, action, outcome, _ in entries])
        )
        # Only a subscription scene that disables notifications may record one extra pull
        # right before `close` to consume the disable's terminal event.
        if (
            "notify-disable" in template
            and len(collapsed) == len(template) + 1
            and collapsed[-2] == "notify-pull"
            and collapsed[-1] == "close"
        ):
            collapsed = collapsed[:-2] + ["close"]
        if collapsed != list(template):
            raise RuntimeError(
                "the App's recorded actions do not describe this scene: "
                f"{collapsed} != {list(template)}"
            )
        return collapsed

    def _require_trace(self, observed: list[str]) -> list[str]:
        if observed != list(self._scene.trace):
            raise RuntimeError(
                f"native observations do not describe the {self._scene.name} scene: "
                f"{observed}"
            )
        return observed

    # -- witnesses ------------------------------------------------------------

    def _publish(
        self,
        raw: Path,
        scene: SceneEvidence,
        per_phase: dict[str, dict[str, Any]],
        failure: BaseException | None,
    ) -> None:
        """Write the driver's witnesses; a failed scene still explains itself."""
        phases: list[dict[str, Any]] = []
        published_once: set[str] = set()
        for phase in self._phases:
            result = per_phase.get(phase.name)
            entry: dict[str, Any] = {
                "name": phase.name,
                "host": phase.host,
                "steps": len(self._steps(phase)),
                "result": None,
                "status": "failed",
                "step_seconds_total": None,
                **self._phase_extra(result or {}),
            }
            if result is not None:
                if self.one_process and self._run_document is not None:
                    # One process ran the whole scene: publish that run once, then each
                    # phase's own slice, so a reviewer sees both the run and the view a
                    # derivation consumed.
                    run_name = f"scene-{_slug(self._scene.name)}.json"
                    if run_name not in published_once:
                        publish_new_json(self._output / run_name, self._run_document)
                        published_once.add(run_name)
                published = f"phase-{_slug(phase.name)}.json"
                receipt_name = f"receipt-{_slug(phase.name)}.json"
                if published not in published_once:
                    publish_new_json(self._output / published, result)
                    if isinstance(result.get("receipt"), dict):
                        publish_new_json(self._output / receipt_name, result["receipt"])
                    published_once.add(published)
                entry.update(
                    result=published,
                    status=result.get("status", "failed"),
                    step_seconds_total=result.get("step_seconds_total"),
                )
                self._publish_diagnostics(raw, phase, result)
            phases.append(entry)
        record = {
            "schema_version": 1,
            "scope": self.record_scope,
            "run_id": self._run_id,
            "kind": self.kind,
            "session_id": self.session,
            "device": self._device,
            "app_id": self._app_id,
            **self._artifact(),
            "plan": scene.name,
            "phases": phases,
            "steps": sum(entry["steps"] for entry in phases),
            "status": "failed" if failure is not None else "passed",
            "primary_error": None
            if failure is None
            else "".join(format_exception_only(failure)).strip(),
        }
        if scene.kind in FAULT_KINDS:
            record["completed_handoffs"] = self._completed_handoffs
            if self._hold is not None:
                try:
                    record["peer_hold"] = self._hold.evidence()
                except (
                    Exception
                ) as error:  # Keep a failed scene's original error and App receipts.
                    if failure is None:
                        raise
                    record["peer_hold_error"] = str(error)
        publish_new_json(self._output / "record.json", record)

    # -- retirement -----------------------------------------------------------

    def require_closed(self) -> None:
        """Nothing resident: every phase returns only after its driver run has exited."""

    def close(self, deadline: float) -> None:
        """Nothing to retire; the driver runs are over before `drive` returns."""


__all__ = ["PHASES", "PLANNED_SCENES", "NativeSceneDriver", "Phase"]
