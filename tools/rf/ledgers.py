"""Declarative expected action-ledger templates for managed RF scenes."""

from __future__ import annotations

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
