"""What a managed scene *means*, driven without any platform.

`scene_native` owns the scene vocabulary and its derivations: which phases run, where the host
must act between two runs of the App, how one process-wide receipt is sliced back into phase
views, what each scene's own receipt must prove, and what a failed scene still publishes. That
logic used to be reachable only through the iOS executor's tests, which made an Android-only
bug look like an iOS-only bug — and priced every new scene as an xctestrun plus a patched lane.

Two drivers carry the tests here, and both implement only the seams the scene driver declares
(artifact, platform refusal, candidate binding, and one plan run or one phase run):

* `_InProcessDriver` runs a whole scene as one process, so a test about the vocabulary —
  phases, host actions, slicing, publishing — needs no receipt at all.
* `_ScriptedDriver` answers one phase at a time with a result the test wrote, so a test about a
  *derivation* supplies only "what the App said" and never touches a platform module.

A test that needs a real lane belongs in that lane's own module; a test that needs only the
vocabulary or a derivation belongs here. Every managed scene's derivation is covered here, and
the lane modules pin only what their executor alone can answer (artifact, plan naming, attach
mode, exit codes, exported attachments).
"""

from __future__ import annotations

import json
import time
import types
import uuid
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import Any
from unittest.mock import patch

from tests.peripherals.nrf52840.fixture_profile import load_slot_profile
from tools.rf import inproc_driver, run_status
from tools.rf.driver import (
    _RECOVERY_CYCLE_LEDGER,
    AUTO_CONNECT_LEDGER,
    BACKGROUND_LEDGER,
    CANCEL_CONNECT_LEDGERS,
    CANCELLATION_LEDGER_PREFIX,
    CONNECT_FAILURE_LEDGER,
    DESCRIPTOR_IO_LEDGER,
    DISCONNECT_LEDGER,
    GATT_TARGET_KEYS,
    INVENTORY_ADOPT_LEDGER,
    IO_LEDGER,
    LINK_FACTS_LEDGER,
    REJECT_ATT_RESULT,
    SCAN_LEDGER,
    SUBSCRIPTION_KINDS,
    SUBSCRIPTION_LEDGER,
    UNSUPPORTED_CODE,
    WRITE_REJECT_LEDGER,
    NativeSceneDriver,
    Phase,
)
from tools.rf.evidence import (
    AUTO_CONNECT_SCENE,
    BACKGROUND_SCENE,
    CANCEL_CONNECT_SCENE,
    CANCELLATION_SCENE,
    CCC_DISABLE_REJECT_SCENE,
    CCC_ENABLE_REJECT_SCENE,
    CONNECT_FAILURE_SCENE,
    DESCRIPTOR_IO_SCENE,
    DISCONNECT_SCENE,
    INDICATION_SCENE,
    INVENTORY_ADOPT_SCENE,
    IO_SCENE,
    LINK_FACTS_SCENE,
    NOTIFICATION_SCENE,
    RECOVERY_SCENE,
    SCAN_SCENE,
    SCENES,
    WRITE_REJECT_SCENE,
    render_gatt_value,
)
from tools.rf.plans import STATUS_ID
from tools.scenes import receipts

LOCAL_NAME = "RF-Test-A"
DEVICE = "00000000-0000-0000-0000-000000000000"
# The one frame shape every read is decoded as; this test is about slicing, not about
# which facts a scene asserts.
FRAME = ";".join(f"{key}=none" for key in run_status.KEYS)
SERVICE_UUID = "fd600000-0000-4000-8000-000000000000"
SUBSCRIPTION = {
    "uuid": "fd600000-0000-4000-8000-000000000001",
    "mode": "notification",
    "value": "ef",
}
DESCRIPTOR_IO_GATT = {
    "uuid": SUBSCRIPTION["uuid"],
    "cud_uuid": "00002901-0000-1000-8000-00805f9b34fb",
    "cud_initial_hex": b"Events".hex(),
    "cud_write": "Changed",
}
ADVERTISED = (
    f'exists label=name="{LOCAL_NAME}"; rssi=-50; connectable=true\n'
    f"services={SERVICE_UUID}"
)
# The one read/write target these tests declare, and the capabilities the profile reports for
# it. A scene may only attempt what the peer's own topology says it supports.
IO = {
    "uuid": "fd600000-0000-4000-8000-000000000001",
    "write": "7",
    "write_no_response": "8",
}
IO_PROPERTIES = "read,write,writeNoResponse"


def _frame(**facts: str) -> dict[str, str]:
    """One `run-status` read: every key the App renders, with these facts overriding `none`."""
    return {**{key: "none" for key in run_status.KEYS}, **facts}


def _ledger(*actions: str) -> str:
    """The App's own ordered action record, as it renders it."""
    entries = "\n".join(
        f"{index}|{action}|succeeded|" for index, action in enumerate(actions, start=1)
    )
    return f"omitted=0\n{entries}"


def _scan_projection() -> dict[str, dict[str, str]]:
    return {
        "initial": _frame(state="idle", page="Tests", scan="idle"),
        "started": _frame(state="started", scan="idle"),
        "scanning": _frame(
            state="started", scan="running", scanTotal="2", scanFilter=SERVICE_UUID
        ),
        "stopped": _frame(state="started", scan="stopped"),
        "closed": _frame(state="closed", scan="ownerClosed"),
    }


def _subscription_projection(
    mode: str = "notification",
) -> tuple[dict[str, dict[str, str]], dict[str, dict[str, str]]]:
    """The two phases of a subscription scene: what it established, what it collected."""
    subscribe = {
        "initial": _frame(state="idle", scan="idle"),
        "started": _frame(state="started", scan="idle"),
        "scanning": _frame(state="started", scan="running", scanTotal="2"),
        "stopped": _frame(state="started", scan="stopped"),
        "linked": _frame(state="started", link="connected"),
        "topology": _frame(
            state="started",
            link="connected",
            gatt="ready",
            gattMatch="one",
            gattTarget=SUBSCRIPTION["uuid"],
            gattProps="read,notify,indicate",
        ),
        "subscribed": _frame(
            state="started",
            link="connected",
            gatt="ready",
            notify="subscribed",
            notifyMode=mode,
            gattMatch="one",
        ),
    }
    collect = {
        "notified": _frame(
            state="started",
            notify="subscribed",
            notifyTotal="1",
            notifyMode=mode,
        ),
        "ended": _frame(state="started", notify="ended", notifyTotal="1"),
        "closed": _frame(state="closed", notify="ended", notifyTotal="1"),
    }
    return subscribe, collect


def _io_projection(*, properties: str = IO_PROPERTIES) -> dict[str, dict[str, str]]:
    """The read/write scene's one phase: what it reached, and what the peer declared."""
    return {
        "initial": _frame(state="idle", scan="idle"),
        "started": _frame(state="started", scan="idle"),
        "scanning": _frame(state="started", scan="running", scanTotal="2"),
        "stopped": _frame(state="started", scan="stopped"),
        "linked": _frame(state="started", link="connected"),
        "topology": _frame(
            state="started",
            link="connected",
            gatt="ready",
            gattMatch="one",
            gattTarget=IO["uuid"],
            gattProps=properties,
        ),
        "closed": _frame(state="closed", link="connected", gatt="ready"),
    }


def _io_values(
    *,
    readback: str = "1 bytes [37]",
    readback_nr: str = "1 bytes [38]",
    rssi: str = "-53 dBm",
) -> dict[str, str]:
    """What the App rendered for this scene's read/write/readback/NR-write/NR-readback/RSSI."""
    characteristic = IO["uuid"]
    return {
        "io-initial": f"{characteristic}: 1 bytes [00]",
        "io-written": f"{characteristic}: wrote 1 bytes (withResponse)",
        "io-readback": f"{characteristic}: {readback}",
        "io-written-nr": f"{characteristic}: wrote 1 bytes (withoutResponse)",
        "io-readback-nr": f"{characteristic}: {readback_nr}",
        "io-rssi": rssi,
    }


def _disconnect_projection() -> dict[str, dict[str, dict[str, str]]]:
    """An operator end: the lane the link carried, then the end the App submitted."""
    return {
        "open": {
            "initial": _frame(state="idle", scan="idle"),
            "started": _frame(state="started", scan="idle"),
            "scanning": _frame(state="started", scan="running", scanTotal="2"),
            "stopped": _frame(state="started", scan="stopped"),
            "linked": _frame(state="started", link="connected"),
            "topology": _frame(
                state="started",
                link="connected",
                gatt="ready",
                gattMatch="one",
                gattTarget=IO["uuid"],
                gattProps=IO_PROPERTIES,
            ),
            "subscribed": _frame(
                state="started",
                link="connected",
                gatt="ready",
                gattMatch="one",
                notify="subscribed",
                notifyMode=SUBSCRIPTION["mode"],
            ),
        },
        "value": {
            "notified": _frame(
                state="started",
                notify="subscribed",
                notifyMode=SUBSCRIPTION["mode"],
                notifyTotal="1",
            ),
        },
        "sever": {
            "severed": _frame(
                state="started",
                link="disconnected",
                linkEnd="requested",
                notify="ended",
                notifyTotal="1",
            ),
            "silent": _frame(
                state="started",
                link="disconnected",
                linkEnd="requested",
                notify="ended",
                notifyTotal="1",
            ),
            "closed": _frame(
                state="closed",
                link="disconnected",
                linkEnd="requested",
                notify="ended",
            ),
        },
    }


def _disconnect_ledger(*, disconnect_wait: str = "succeeded") -> str:
    """The App's own record: reach, read, subscribe, one value, then the end it submitted."""
    detail = (
        "operation/bleng.timeout: expired" if disconnect_wait != "succeeded" else ""
    )
    return _ledger_from(
        [
            (
                action,
                disconnect_wait if action == "disconnect-wait" else "succeeded",
                detail if action == "disconnect-wait" else "",
            )
            for action in DISCONNECT_LEDGER
        ]
    )


def _connect_failure_projection() -> dict[str, dict[str, dict[str, str]]]:
    """The peer was found, then the attempt it could not answer."""
    return {
        "open": {
            "initial": _frame(state="idle", scan="idle"),
            "started": _frame(state="started", scan="idle"),
            "scanning": _frame(state="started", scan="running", scanTotal="2"),
            "stopped": _frame(state="started", scan="stopped"),
        },
        "attempt": {
            "refused": _frame(
                state="started",
                link="none",
                linkEnd="none",
                failure="observation/bleng.timeout",
            ),
            "silent": _frame(
                state="started",
                link="none",
                linkEnd="none",
                failure="observation/bleng.timeout",
            ),
            "closed": _frame(state="closed", link="none", linkEnd="none"),
        },
    }


def _connect_failure_ledger(
    *,
    wait_outcome: str = "failed",
    detail: str = "observation/bleng.timeout: the wait expired",
    extra: tuple[str, ...] = (),
) -> str:
    """The App's own record of one accepted submission and one failed wait."""
    entries = [
        (
            action,
            wait_outcome if action == "connect-wait" else "succeeded",
            detail if action == "connect-wait" else "",
        )
        for action in CONNECT_FAILURE_LEDGER[:-1]
    ]
    entries += [(action, "succeeded", "") for action in extra]
    entries.append(("close", "succeeded", ""))
    return _ledger_from(entries)


def _link_facts_projection(*, unsupported: bool = False) -> dict[str, dict[str, str]]:
    """One live link and the four answers the platform gave about it."""
    refusal = f"submission/{UNSUPPORTED_CODE}"
    # Android's link starts at the default ATT MTU (23 -> 20-byte payload) and moves after a
    # request; a platform that refuses the request must report the limits it already had.
    limits = "20/20"
    after = "244/244" if not unsupported else limits

    def answered(key: str) -> dict[str, str]:
        if not unsupported:
            return _frame(state="started", link="connected", **{key: "done"})
        return _frame(
            state="started",
            link="connected",
            failure=refusal,
            **{key: "unsupported"},
        )

    return {
        "facts": {
            "initial": _frame(state="idle", scan="idle"),
            "started": _frame(state="started", scan="idle"),
            "scanning": _frame(state="started", scan="running", scanTotal="2"),
            "stopped": _frame(state="started", scan="stopped"),
            "linked": _frame(state="started", link="connected"),
            "mtu": _frame(
                state="started",
                link="connected",
                mtu="done",
                mtuWrites=limits,
                mtuQueryTotal="1",
            ),
            "mtuRequest": answered("mtuRequest"),
            "mtuAfter": _frame(
                state="started",
                link="connected",
                mtu="done",
                mtuWrites=after,
                mtuQueryTotal="2",
            ),
            "phy": _frame(
                state="started",
                link="connected",
                phy="unsupported" if unsupported else "done",
                phyValue="none" if unsupported else "le1m/le1m",
                phyQueryTotal="1",
                failure=refusal if unsupported else "none",
            ),
            "phyRequest": answered("phyRequest"),
            "phyAfter": _frame(
                state="started",
                link="connected",
                phy="unsupported" if unsupported else "done",
                phyValue="none" if unsupported else "le2m/le2m",
                phyQueryTotal="2",
                failure=refusal if unsupported else "none",
            ),
            "priority": answered("priority"),
            "refresh": answered("refresh"),
            "recovered": _frame(
                state="started",
                link="connected",
                gatt="ready",
                gattRead="done",
                gattReadTotal="1",
            ),
            "closed": _frame(state="closed", link="connected"),
        }
    }


def _link_facts_ledger(*, unsupported: bool = False, detail: str | None = None) -> str:
    """The App's own record: one submission and one wait per fact."""
    refusal = (
        detail
        if detail is not None
        else f"submission/{UNSUPPORTED_CODE}: no capability"
    )
    refused = (
        {
            "mtu-request-wait",
            "phy-query-wait",
            "phy-request-wait",
            "priority-wait",
            "refresh-wait",
        }
        if unsupported
        else set()
    )
    return _ledger_from(
        [
            (action, "failed", refusal)
            if action in refused
            else (action, "succeeded", "")
            for action in LINK_FACTS_LEDGER
        ]
    )


def _descriptor_io_projection(
    mode: str = "notification",
) -> dict[str, dict[str, dict[str, str]]]:
    """One live link whose CCCD tracks the App's subscription in both directions."""
    enabled = "0100" if mode == "notification" else "0200"
    return {
        "descriptor": {
            "initial": _frame(state="idle", scan="idle"),
            "started": _frame(state="started", scan="idle"),
            "scanning": _frame(state="started", scan="running", scanTotal="2"),
            "stopped": _frame(state="started", scan="stopped"),
            "linked": _frame(state="started", link="connected"),
            "topology": _frame(
                state="started",
                link="connected",
                gatt="ready",
                gattMatch="one",
                gattTarget=SUBSCRIPTION["uuid"],
                gattProps="read,notify,indicate",
            ),
            "cccd-initial": _frame(
                state="started",
                link="connected",
                descriptor="done",
                descriptorValue="0000",
                descriptorReadTotal="1",
            ),
            "subscribed": _frame(
                state="started", link="connected", notify="subscribed", notifyMode=mode
            ),
            "cccd-enabled": _frame(
                state="started",
                link="connected",
                descriptor="done",
                descriptorValue=enabled,
                descriptorReadTotal="2",
            ),
            "ended": _frame(state="started", link="connected", notify="ended"),
            "cccd-cleared": _frame(
                state="started",
                link="connected",
                descriptor="done",
                descriptorValue="0000",
                descriptorReadTotal="3",
            ),
            "cccd-written": _frame(
                state="started",
                link="connected",
                descriptor="done",
                descriptorValue="0000",
                descriptorWrite="unsupported",
                descriptorReadTotal="3",
                failure=f"submission/{UNSUPPORTED_CODE}",
            ),
            "cccd-unchanged": _frame(
                state="started",
                link="connected",
                descriptor="done",
                descriptorValue="0000",
                descriptorReadTotal="4",
            ),
            "cud-initial": _frame(
                state="started",
                link="connected",
                descriptor="done",
                descriptorValue=DESCRIPTOR_IO_GATT["cud_initial_hex"],
                descriptorReadTotal="5",
            ),
            "cud-written": _frame(
                state="started",
                link="connected",
                descriptor="done",
                descriptorValue=DESCRIPTOR_IO_GATT["cud_initial_hex"],
                descriptorWrite="done",
                descriptorReadTotal="5",
                failure="none",
            ),
            "cud-readback": _frame(
                state="started",
                link="connected",
                descriptor="done",
                descriptorValue=DESCRIPTOR_IO_GATT["cud_write"].encode("utf-8").hex(),
                descriptorReadTotal="6",
            ),
            "closed": _frame(state="closed", link="connected"),
        }
    }


def _descriptor_io_ledger(*, refused_at: str = "descriptor-write-wait") -> str:
    """The descriptor scene's ledger with the required CCCD-write `not_supported` refusal."""
    detail = f"submission/{UNSUPPORTED_CODE}: direct CCCD write is not supported"
    entries: list[tuple[str, str, str]] = []
    refused_once = False
    skipped_first_wait = False
    for action in DESCRIPTOR_IO_LEDGER:
        if (
            refused_at == "descriptor-write"
            and action == "descriptor-write-wait"
            and not skipped_first_wait
        ):
            skipped_first_wait = True
            continue
        if action == refused_at and not refused_once:
            refused_once = True
            entries.append((action, "failed", detail))
        else:
            entries.append((action, "succeeded", ""))
    return _ledger_from(entries)


def _background_ledger() -> str:
    """One session, one subscribe, two succeeded pulls across backgrounding, one close."""
    entries: list[tuple[str, str, str]] = []
    for action in BACKGROUND_LEDGER:
        if action == "notify-pull":
            entries.append(("notify-pull", "succeeded", ""))
            entries.append(("notify-pull", "succeeded", ""))
        else:
            entries.append((action, "succeeded", ""))
    return _ledger_from(entries)


def _cancel_connect_projection(
    *,
    link: str = "none",
    link_end: str = "none",
    failure: str = "operation/bleng.cancelled",
) -> dict[str, dict[str, dict[str, str]]]:
    """Three phases: scan, withdraw+connect+cancel, resume+quiet window."""
    return {
        "open": {
            "initial": _frame(state="idle", scan="idle"),
            "started": _frame(state="started", scan="idle"),
            "scanning": _frame(state="started", scan="running", scanTotal="2"),
            "stopped": _frame(state="started", scan="stopped"),
        },
        "cancel": {
            "cancelled": _frame(
                state="started",
                link=link,
                linkEnd=link_end,
                failure=failure,
            ),
        },
        "settle": {
            "silent": _frame(
                state="started",
                link=link,
                linkEnd=link_end,
                failure=failure,
            ),
            "closed": _frame(state="closed", link="none", linkEnd="none"),
        },
    }


def _cancel_connect_ledger(
    *,
    wait_outcome: str = "failed",
    detail: str = "operation/bleng.cancelled: Bleng operation was cancelled",
    swapped: bool = False,
) -> str:
    """The App's record of one connect cancelled while in-flight."""
    base = [
        ("start", "succeeded", ""),
        ("begin-scan", "succeeded", ""),
        ("scan-start-wait", "succeeded", ""),
        ("scan-pull", "succeeded", ""),
        ("scan-stop", "succeeded", ""),
        ("auto-connect", "succeeded", ""),
    ]
    if swapped:
        base.append(("cancel-connect", "succeeded", ""))
        base.append(("auto-connect-wait", wait_outcome, detail))
    else:
        base.append(("auto-connect-wait", wait_outcome, detail))
        base.append(("cancel-connect", "succeeded", ""))
    base.append(("close", "succeeded", ""))
    return _ledger_from(base)


def _inventory_adopt_projection(
    *,
    devices: str = "done",
    count: str = "1",
    peer: str = "yes",
    adopt: str = "done",
    adopt_failure: str = "none",
    adopt_link: str = "connected",
    platform_adopt: str = "done",
    platform_matches: str = "yes",
    bonded: str = "done",
    companion: str = "done",
    reconnect_link: str = "connected",
) -> dict[str, dict[str, dict[str, str]]]:
    """Two phases: connected/bonded/companion inventory + adopts + disconnect, then no-scan reconnect."""

    def kind_frame(kind: str, answer: str) -> dict[str, str]:
        if answer == "done":
            return _frame(
                state="started",
                link="connected",
                devices="done",
                devicesKind=kind,
                devicesCount="0",
            )
        return _frame(
            state="started",
            link="connected",
            devices="unsupported",
            devicesKind=kind,
            failure="submission/" + UNSUPPORTED_CODE,
        )

    return {
        "open": {
            "initial": _frame(state="idle", scan="idle"),
            "started": _frame(state="started", scan="idle"),
            "scanning": _frame(state="started", scan="running", scanTotal="2"),
            "stopped": _frame(state="started", scan="stopped"),
            "linked": _frame(state="started", link="connected"),
            "devices": _frame(
                state="started",
                link="connected",
                devices=devices,
                devicesCount=count,
                devicesPeer=peer,
            ),
            "adopt": _frame(
                state="started",
                link=adopt_link,
                devices="done",
                adopt=adopt,
                failure=adopt_failure,
            ),
            "platformAdopt": _frame(
                state="started",
                link="connected",
                devices="done",
                platformAdopt=platform_adopt,
                platformAdoptMatches=platform_matches,
            ),
            "bonded": kind_frame("bonded", bonded),
            "companion": kind_frame("companion", companion),
            "disconnected": _frame(
                state="started",
                link="disconnected",
                linkEnd="requested",
            ),
        },
        "reconnect": {
            "reconnected": _frame(
                state="started",
                link=reconnect_link,
                linkEnd="none",
            ),
            "closed": _frame(state="closed", link="connected"),
        },
    }


def _auto_connect_projection(
    *, answer: str = "done", link: str = "connected", failure: str = "none"
) -> dict[str, dict[str, dict[str, str]]]:
    """Three phases: the peer is found, the standing request is made while it is away, then
    the platform's answer is read after the host restores it."""
    return {
        "open": {
            "initial": _frame(state="idle", scan="idle"),
            "started": _frame(state="started", scan="idle"),
            "scanning": _frame(state="started", scan="running", scanTotal="2"),
            "stopped": _frame(state="started", scan="stopped"),
        },
        "arm": {
            "submitted": _frame(
                state="started", scan="stopped", auto="pending", link="connecting"
            ),
        },
        "settle": {
            "auto": _frame(state="started", auto=answer, link=link, failure=failure),
            "closed": _frame(state="closed"),
        },
    }


class _Emitter:
    """The peer's own emission over single-protocol `publish`."""

    def __init__(self, value: bytes) -> None:
        self.value = value
        self.roles: list[str] = []

    def publish(
        self,
        role: str,
        value: bytes,
        *,
        mode: str = "notify",
        conn_id: int | None = None,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        del conn_id, timeout
        if value != self.value:
            raise RuntimeError(
                "the fixture emitted a value the profile does not declare: "
                f"{value.hex()} != {self.value.hex()}"
            )
        self.roles.append(role)
        return {"event": "ack", "op": "publish", "role": role, "mode": mode}


class _Peer:
    """Fake single-protocol `NrfixGattController` recording every host action."""

    def __init__(self, value: bytes | None = None) -> None:
        self.value = value
        self.calls: list[str] = []
        self.roles: list[str] = []

    def publish(
        self,
        role: str,
        value: bytes,
        *,
        mode: str = "notify",
        conn_id: int | None = None,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        del conn_id, timeout
        if self.value is None:
            raise RuntimeError(f"this scene must not emit, but it emitted on {role!r}")
        if value != self.value:
            raise RuntimeError(
                "the fixture emitted a value the profile does not declare: "
                f"{value.hex()} != {self.value.hex()}"
            )
        self.roles.append(role)
        self.calls.append(f"publish:{role}")
        return {"event": "ack", "op": "publish", "role": role, "mode": mode}

    def end_link(
        self,
        *,
        conn_id: int | None = None,
        reason: int = 0x13,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        del conn_id, timeout
        self.calls.append("drop")
        return {"event": "peer-disconnected", "conn_id": 1, "reason": reason}

    def wait_disconnected(self, *, timeout: float | None = None) -> dict[str, Any]:
        del timeout
        self.calls.append("settle")
        return {"event": "peer-disconnected", "conn_id": 1, "reason": 0x13}

    def query_state(self, *, timeout: float | None = None) -> dict[str, Any]:
        del timeout
        self.calls.append("resume")
        return {"event": "state", "mode": 1, "active_connections": 0}

    def update_advertising(
        self,
        local_name: str,
        *,
        connectable: bool = True,
        mfg_company_id: int = 0x0059,
        mfg_payload_hex: str = "",
        tx_power_dbm: int = 0,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        del mfg_company_id, mfg_payload_hex, tx_power_dbm, timeout
        self.calls.append("resume" if connectable else "withdraw")
        return {
            "event": "advertising-updated",
            "local_name": local_name,
            "connectable": connectable,
        }


class _FaultPeer(_Peer):
    """Fake single-protocol `NrfixGattController` supporting deferred fault holds."""

    def __init__(
        self,
        root: Path,
        scene,
        mode: str = "notification",
        *,
        profile=None,
    ) -> None:
        del root, mode
        prof = load_slot_profile("a") if profile is None else profile
        super().__init__(prof.notification_value)
        self.profile = prof
        self.remote_value = prof.characteristic_for_role("read-write").initial_value
        self._seq = 0
        self._armed: dict[int, Any] = {}

    def arm_fault(
        self, request, *, conn_id: int | None = None, timeout: float | None = None
    ):
        del conn_id, timeout
        self._seq += 1
        seq = self._seq
        self._armed[seq] = request
        self.calls.append(f"arm:{request.operation}:{request.role}")
        return seq, {"event": "ack", "op": "arm-fault", "seq": seq}

    def wait_fault_held(
        self, seq: int, *, timeout: float | None = None
    ) -> dict[str, Any]:
        del timeout
        if seq not in self._armed:
            raise RuntimeError(f"unknown fault seq {seq}")
        self.calls.append("held:armed")
        return {"event": "fault-held", "conn_id": 1, "seq": seq}

    def resolve_fault(
        self,
        seq: int,
        *,
        decision: str,
        att_error_code: int = 0,
        conn_id: int | None = None,
        timeout: float | None = None,
    ) -> dict[str, Any]:
        del conn_id, timeout
        if seq not in self._armed:
            raise RuntimeError(f"unknown fault seq {seq}")
        self.calls.append(f"release:{decision}")
        return {
            "event": "fault-completed",
            "conn_id": 1,
            "seq": seq,
            "outcome": 1 if decision == "commit" else 2,
            "att_code": att_error_code if decision == "reject" else 0,
        }


def _write_reject_projection() -> dict[str, dict[str, dict[str, str]]]:
    """The three phases of the refused-write scene: reach, parked write, settlement."""
    opened = {
        "initial": _frame(state="idle", scan="idle"),
        "started": _frame(state="started", scan="idle"),
        "scanning": _frame(state="started", scan="running", scanTotal="2"),
        "stopped": _frame(state="started", scan="stopped"),
        "linked": _frame(state="started", link="connected"),
        "topology": _frame(
            state="started",
            link="connected",
            gatt="ready",
            gattMatch="one",
            gattTarget=IO["uuid"],
            gattProps=IO_PROPERTIES,
        ),
    }
    dispatch = {
        "dispatched": _frame(state="started", link="connected", gatt="ready"),
    }
    # The refusal is the peer's own ATT status, so the App's failure identity is that status
    # and nothing else. The value is still the pre-write one, which is what makes the
    # refusal meaningful: a refused write changed nothing.
    settle = {
        "rejected": _frame(
            state="started",
            link="connected",
            gatt="ready",
            gattRead="done",
            gattReadTotal="1",
            failure=f"apple/{REJECT_ATT_RESULT}",
        ),
        "closed": _frame(state="closed", failure=f"apple/{REJECT_ATT_RESULT}"),
    }
    return {"open": opened, "dispatch": dispatch, "settle": settle}


def _dispatch_ledger(*, pending: bool = True) -> str:
    """The App's record at the moment the parked write is still outstanding."""
    first_wait = WRITE_REJECT_LEDGER.index("gatt-write-wait")
    entries = [(action, "succeeded", "") for action in WRITE_REJECT_LEDGER[:first_wait]]
    entries.append(("gatt-write-wait", "pending" if pending else "succeeded", ""))
    return _ledger_from(entries)


def _write_reject_ledger(
    *, outcome: str = "failed", detail: str | None = None, refused_attempt: int = 1
) -> str:
    """The App's own record: one refused write wait, in the sequence this scene ran.

    The sequence comes from the contract (`WRITE_REJECT_LEDGER`), so a change to what this
    scene records cannot leave the fake describing an older scene.
    """
    refused = detail or (
        f"gatt/gatt: the peer refused the write [apple/{REJECT_ATT_RESULT} "
        "CBATTErrorDomain: The value's length is invalid.]"
    )
    lines = ["omitted=0"]
    attempt = 0
    for sequence, action in enumerate(WRITE_REJECT_LEDGER, start=1):
        if action == "gatt-write-wait":
            attempt += 1
            if attempt == refused_attempt:
                lines.append(f"{sequence}|{action}|{outcome}|{refused}")
                continue
        lines.append(f"{sequence}|{action}|succeeded|")
    return "\n".join(lines)


def _cancellation_projection() -> dict[str, dict[str, dict[str, str]]]:
    """The four phases of the cancellation scene: reach, held read, queued read, recovery."""
    opened = {
        "initial": _frame(state="idle", scan="idle"),
        "started": _frame(state="started", scan="idle"),
        "scanning": _frame(state="started", scan="running", scanTotal="2"),
        "stopped": _frame(state="started", scan="stopped"),
        "linked": _frame(state="started", link="connected"),
        "topology": _frame(
            state="started",
            link="connected",
            gatt="ready",
            gattMatch="one",
            gattTarget=IO["uuid"],
            gattProps=IO_PROPERTIES,
        ),
    }
    hold = {
        "held": _frame(
            state="started",
            link="connected",
            gatt="ready",
            gattMatch="one",
            gattRead="waiting",
            gattReads="1",
        ),
    }
    queue = {
        "queued": _frame(state="started", gattRead="waiting", gattReads="2"),
        "cancelled": _frame(state="started", gattRead="cancelled", gattReads="1"),
    }
    settle = {
        "completed": _frame(
            state="started", gattRead="done", gattReads="0", gattReadTotal="2"
        ),
        "recovered": _frame(
            state="started", gattRead="done", gattReads="0", gattReadTotal="3"
        ),
        "closed": _frame(state="closed", gattRead="done", gattReadTotal="3"),
    }
    return {"open": opened, "hold": hold, "queue": queue, "settle": settle}


def _cancellation_ledger(
    *,
    cancel: bool = True,
    detail: str = "operation/bleng.cancelled: Bleng operation was cancelled",
) -> str:
    """The App's own record: three read submissions, exactly one cancelled wait, one close.

    The prefix is the shared read/write preamble, taken from the contract rather than copied,
    so a change to what every read scene records cannot leave this fake behind.
    """
    entries: list[tuple[str, str, str]] = [
        (action, "succeeded", "") for action in CANCELLATION_LEDGER_PREFIX
    ]
    for index in range(3):
        entries.append(("gatt-read", "succeeded", ""))
        if index == 1 and cancel:
            entries.append(("gatt-read-wait", "failed", detail))
            entries.append(("gatt-read-cancel", "succeeded", ""))
        else:
            entries.append(("gatt-read-wait", "succeeded", ""))
    entries.append(("close", "succeeded", ""))
    lines = ["omitted=0"]
    for sequence, (action, outcome, text) in enumerate(entries, start=1):
        lines.append(f"{sequence}|{action}|{outcome}|{text}")
    return "\n".join(lines)


def _ccc_open_projection(
    *, properties: str = "read,notify,indicate"
) -> dict[str, dict[str, str]]:
    """The preamble every CCC scene shares: reach the peer, resolve the descriptor."""
    return {
        "initial": _frame(state="idle", scan="idle"),
        "started": _frame(state="started", scan="idle"),
        "scanning": _frame(state="started", scan="running", scanTotal="2"),
        "stopped": _frame(state="started", scan="stopped"),
        "linked": _frame(state="started", link="connected"),
        "topology": _frame(
            state="started",
            link="connected",
            gatt="ready",
            gattMatch="one",
            gattTarget=SUBSCRIPTION["uuid"],
            gattProps=properties,
        ),
    }


def _ccc_enable_projection(
    mode: str = "notification",
) -> dict[str, dict[str, dict[str, str]]]:
    """A refused enable, the retry that establishes, and the value it then delivers."""
    return {
        "open": _ccc_open_projection(),
        "enable": {"held": _frame(state="started", notify="enabling")},
        "settle": {
            "rejected": _frame(
                state="started",
                notify="failed",
                failure=f"apple/{REJECT_ATT_RESULT}",
            ),
            "recovered": _frame(
                state="started",
                notify="subscribed",
                notifyMode=mode,
            ),
        },
        "collect": {
            "notified": _frame(
                state="started",
                notify="subscribed",
                notifyMode=mode,
                notifyTotal="1",
            ),
            "ended": _frame(state="started", notify="ended", notifyTotal="1"),
            "closed": _frame(state="closed", notify="ended"),
        },
    }


def _ccc_enable_ledger(*, failure: str | None = None) -> str:
    """One refused enable wait, one accepted retry, one value, one disable."""
    entries: list[tuple[str, str, str]] = [
        (action, "succeeded", "")
        for action in (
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
        )
    ]
    entries.append(
        (
            "notify-enable-wait",
            "failed",
            failure or f"[apple/{REJECT_ATT_RESULT} CBATTErrorDomain: Unlikely error.]",
        )
    )
    entries.extend(
        [
            ("notify-enable", "succeeded", ""),
            ("notify-enable-wait", "succeeded", ""),
            ("notify-pull", "succeeded", ""),
            ("notify-disable", "succeeded", ""),
            ("notify-disable-wait", "succeeded", ""),
            ("close", "succeeded", ""),
        ]
    )
    return _ledger_from(entries)


def _ccc_disable_projection(
    *, delivered: bool, mode: str = "notification"
) -> dict[str, dict[str, dict[str, str]]]:
    """A refused disable, the probe that decides what the platform still does, its end."""
    return {
        "open": _ccc_open_projection(),
        "subscribe": {
            "subscribed": _frame(state="started", notify="subscribed", notifyMode=mode),
        },
        "value": {
            "notified": _frame(
                state="started",
                notify="subscribed",
                notifyMode=mode,
                notifyTotal="1",
            ),
        },
        "hold": {"held": _frame(state="started", notify="subscribed")},
        "reject": {
            "rejected": _frame(
                state="started",
                notify="unverified",
                failure=f"apple/{REJECT_ATT_RESULT}",
            ),
        },
        "probe": {
            "probed": _frame(
                state="started",
                notify="subscribed" if delivered else "unverified",
                notifyMode=mode,
                notifyTotal="2" if delivered else "1",
            ),
            "ended": _frame(state="started", notify="ended"),
            "closed": _frame(state="closed", notify="ended"),
        },
    }


def _ccc_disable_ledger(
    *, delivered: bool, probe_failure: str = "observation/bleng.timeout: expired"
) -> str:
    """One refused disable wait, the probe pull, then the disable that settles.

    A probe that found the lane silent is the only case where the pull itself may fail, and
    the App has to name that as an observation failure rather than an end.
    """
    entries: list[tuple[str, str, str]] = [
        (action, "succeeded", "")
        for action in (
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
        )
    ]
    entries.append(
        (
            "notify-disable-wait",
            "failed",
            f"[apple/{REJECT_ATT_RESULT} CBATTErrorDomain: Unlikely error.]",
        )
    )
    entries.append(
        (
            "notify-pull",
            "succeeded" if delivered else "failed",
            "" if delivered else probe_failure,
        )
    )
    entries.extend(
        [
            ("notify-disable", "succeeded", ""),
            ("notify-disable-wait", "succeeded", ""),
            ("close", "succeeded", ""),
        ]
    )
    return _ledger_from(entries)


def _ledger_from(entries: list[tuple[str, str, str]]) -> str:
    lines = ["omitted=0"]
    for sequence, (action, outcome, detail) in enumerate(entries, start=1):
        lines.append(f"{sequence}|{action}|{outcome}|{detail}")
    return "\n".join(lines)


def _parked_ledger(action: str, outcome: str) -> str:
    """The App's record at the moment one submission's wait is outstanding."""
    return _ledger_from(
        [
            ("start", "succeeded", ""),
            (action, "succeeded", ""),
            (f"{action}-wait", outcome, ""),
        ]
    )


def _recovery_projection(cycles: int) -> dict[str, dict[str, dict[str, str]]]:
    """N repetitions of one cycle: reach the peer, read once, let the peer end it.

    Cycle 0 also carries `cycle-0-silent` matching `cycle-0-announced` (absorbed passive-disconnect).
    """
    phases: dict[str, dict[str, dict[str, str]]] = {}
    reach = _ccc_open_projection(properties=IO_PROPERTIES)
    for index in range(cycles):
        phases[f"scan:{index}"] = {
            **reach,
            "scanning": _frame(state="started", scan="running"),
            "stopped": _frame(state="started", scan="stopped"),
            "linked": _frame(state="started", scan="stopped", link="connected"),
            "topology": _frame(
                state="started",
                scan="stopped",
                link="connected",
                gatt="ready",
                gattMatch="one",
                gattTarget=IO["uuid"],
                gattProps=IO_PROPERTIES,
                gattRead="done",
                gattReadTotal="1",
            ),
            f"cycle-{index}-served": _frame(
                state="started",
                scan="stopped",
                link="connected",
                gatt="ready",
                gattMatch="one",
                gattRead="done",
                gattReadTotal="1",
            ),
        }
        announce: dict[str, dict[str, str]] = {
            f"cycle-{index}-announced": _frame(
                state="started",
                link="disconnected",
                linkEnd="unrequested",
                failure="gatt/peer",
            ),
            "closed": _frame(state="closed", link="disconnected"),
        }
        if index == 0:
            announce["cycle-0-silent"] = _frame(
                state="started",
                link="disconnected",
                linkEnd="unrequested",
                failure="gatt/peer",
            )
        phases[f"announce:{index}"] = announce
    return phases


def _recovery_ledger(
    cycles: int, *, read_wait: str = "succeeded", closed: bool = True
) -> str:
    """One session's record: each cycle scans, links, discovers and reads on its own."""
    entries: list[tuple[str, str, str]] = [("start", "succeeded", "")]
    detail = "operation/bleng.timeout: expired" if read_wait != "succeeded" else ""
    cycle = tuple(action for action in _RECOVERY_CYCLE_LEDGER if action != "close")
    for _ in range(cycles):
        entries.extend(
            (action, read_wait if action == "gatt-read-wait" else "succeeded", detail)
            for action in cycle
        )
    if closed:
        entries.append(("close", "succeeded", ""))
    return _ledger_from(entries)


def drive_fault(
    driver: NativeSceneDriver, profile, root: Path
) -> tuple[dict, list[str], str]:
    """Exercise a real in-process driver and the fake single-protocol peer, replacing only IPC."""
    scene = driver._scene
    peer = _FaultPeer(root, scene, profile=profile)
    driver._run_id = str(uuid.uuid4())
    tauri = driver._receipt_driver == receipts.TAURI.driver
    target = driver._subscription or driver._gatt
    characteristic = target["uuid"]
    value = f"{characteristic}: {render_gatt_value(peer.remote_value)}"
    notification = render_gatt_value(peer.value)
    if scene == CANCELLATION_SCENE:
        frames = _cancellation_projection()
        values = {
            "queue::cancel": "operation/bleng.cancelled: Bleng operation was cancelled",
            "settle::completed-value": value,
            "settle::recovered-value": value,
            "settle::ledger": _cancellation_ledger(),
        }
    elif scene == WRITE_REJECT_SCENE:
        frames = _write_reject_projection()
        payload = target["write"].encode("ascii")
        values = {
            "open::initial-value": value,
            "dispatch::ledger": _dispatch_ledger(),
            "settle::rejection": f"gatt/gatt: refused [apple/{REJECT_ATT_RESULT} ATT]",
            "settle::unchanged": value,
            "settle::recovered": f"{characteristic}: wrote {len(payload)} bytes (withResponse)",
            "settle::stored": f"{characteristic}: {render_gatt_value(payload)}",
            "settle::ledger": _write_reject_ledger(),
        }
    elif scene == CCC_ENABLE_REJECT_SCENE:
        frames = _ccc_enable_projection()
        values = {
            "enable::ledger": _parked_ledger("notify-enable", "pending"),
            "collect::notify-value": notification,
            "collect::ledger": _ccc_enable_ledger(),
        }
    else:
        assert scene == CCC_DISABLE_REJECT_SCENE
        frames = _ccc_disable_projection(delivered=True)
        values = {
            "hold::ledger": _parked_ledger("notify-disable", "pending"),
            "value::notify-value": notification,
            "probe::probe-value": notification,
            "probe::ledger": _ccc_disable_ledger(delivered=True),
        }
    frames["open"]["topology"]["gattTarget"] = characteristic

    def app(*, plan, on_handoff, **_):
        rows = []
        reads = {}
        for index, step in enumerate(plan["steps"]):
            op = step["op"]
            echo = dict(step)
            observed = {}
            if op == "handoff":
                action = step["action"]
                on_handoff(action)
                observed = (
                    {"action": action, "acknowledged": True}
                    if tauri
                    else {"handoff": action}
                )
            elif op == "tapUntil":
                service, data = driver._expected_service_data
                company, manufacturer = driver._expected_manufacturer_data
                observed = {
                    "scan-latest": (
                        f'exists label=name="{driver._expected_local_name}"; rssi=-50; '
                        f"service=0000{service}-0000-1000-8000-00805f9b34fb: {render_gatt_value(data)}; "
                        f"company={company}: {render_gatt_value(manufacturer)}"
                    )
                }
                if tauri:
                    echo["until"] = {**step["until"], "exists": None}
            elif op == "read":
                key = step["as"]
                phase, name = key.split("::")
                if step["id"] == STATUS_ID:
                    text = ";".join(f"{k}={v}" for k, v in frames[phase][name].items())
                else:
                    text = values[key]
                reads[key] = text
                observed = {"text": text}
                if tauri:
                    echo.update(optional=False, contains=None)
            elif op == "setText":
                observed = {
                    "value": step["text"],
                    "typed": True if tauri else step["id"],
                }
            elif op == "waitAny":
                observed = {"waitAny": "0"}
            elif op == "answerAlert" and tauri:
                echo.pop("timeout", None)
                echo.pop("grace", None)
            rows.append(
                {
                    "index": index,
                    "op": op,
                    "step": echo,
                    "ok": True,
                    "observed": observed,
                }
            )
        receipt = {
            "schema_version": 1,
            "driver": driver._receipt_driver,
            "scene": plan["scene"],
            "run_id": plan["run_id"],
            "verdict": "passed",
            "failure": None,
            "steps": rows,
            "observations": reads,
        }
        if tauri:
            receipt.update(
                mode="harness",
                resources={
                    "callbacks": 0,
                    "connections": 0,
                    "pending_io": 0,
                    "peripherals": 0,
                },
            )
        return receipt

    ipc = (
        inproc_driver.android_ipc
        if driver.platform_name == "android"
        else inproc_driver.ios_ipc
    )
    observations = []
    with (
        patch.object(ipc, "run_harness_plan", side_effect=app),
        patch.object(inproc_driver, "_pace_android_scan_start"),
    ):
        driver.drive(
            scene,
            {
                "deadline": time.monotonic() + 30,
                "timeout": 30,
                "fixture": peer,
                "plan": profile,
                "require_app_authority": lambda: None,
                "observations": observations,
            },
        )
    return (
        driver._handoff_document(),
        observations,
        peer.board.wire.ticket.boot_nonce.hex(),
    )


class _InProcessDriver(NativeSceneDriver):
    """Four seams, no platform: the smallest thing one scene can be driven by.

    The whole scene runs as one process, with the host's actions answered in band, which is
    what makes a test about the vocabulary (phases, slicing, publishing) need no receipt.
    """

    kind = "test-semantics"
    record_scope = "test-semantics-scene"
    one_process = True

    def __init__(self, *, fail: bool = False, **kwargs: Any) -> None:
        self.fail = fail
        self.seams: list[str] = []
        super().__init__(**kwargs)

    def _artifact(self) -> dict[str, Any]:
        return {"test_artifact_sha256": "0" * 64}

    def _require_artifact(self) -> None:
        self.seams.append("artifact")

    def _require_platform(self, *, platform: str, candidate: Any, phone: Any) -> None:
        if platform != "test":
            raise TypeError("this driver is test-only")

    def _bind_candidate(self, candidate: Any, *, require_owner: Any, deadline: float):
        self.seams.append("bind")
        return lambda: None

    def _run_scene_plan(
        self, raw: Path, options: dict[str, Any], *, timeout: float, on_handoff: Any
    ) -> dict[str, Any]:
        self.seams.append("run")
        if self.fail:
            raise RuntimeError("the App never answered")
        steps = self._merged_steps()
        # Every host action the plan announced is answered in band, once per occurrence.
        for step in steps:
            if step.get("op") == "handoff":
                on_handoff(step["action"])
        rows = [
            {"index": index, "step": step, "seconds": 0.0, "observed": {}}
            for index, step in enumerate(steps)
        ]
        return {
            "status": "passed",
            "steps": rows,
            "values": {"ledger": "omitted=0\n1|start|succeeded|\n"},
        }


class _ScriptedDriver(_InProcessDriver):
    """The scene driven by what the App answered, one result per phase.

    `_run_phase` is the executor seam, so a test about a *derivation* supplies the receipt and
    needs no lane, no pinned artifact and no patch of platform code. Overriding the seam
    (rather than patching a module) is also what keeps each test replacing exactly one thing —
    the App's answers — which is convention C1.
    """

    one_process = False

    def __init__(self, *, results: dict[str, dict[str, Any]], **kwargs: Any) -> None:
        self.results = results
        super().__init__(**kwargs)

    def _run_phase(
        self, phase: Phase, raw: Path, options: dict[str, Any], *, timeout: float
    ) -> dict[str, Any]:
        self.seams.append(f"phase:{phase.name}")
        result = self.results[phase.name]
        if result.get("status") != "passed":
            raise RuntimeError(str(result.get("primary_error") or "phase failed"))
        return result


class SceneSemanticsMixin:
    def setUp(self) -> None:
        self._directory = TemporaryDirectory()
        self.root = Path(self._directory.name)
        self.output = self.root / "attempt" / "driver"
        self.run_id = str(uuid.uuid4())

    def tearDown(self) -> None:
        self._directory.cleanup()

    def _driver(self, *, scene=NOTIFICATION_SCENE, fail: bool = False, **extra):
        if scene.kind in SUBSCRIPTION_KINDS:
            extra.setdefault("subscription", SUBSCRIPTION)
        return _InProcessDriver(
            scene=scene,
            device=DEVICE,
            app_id="test.bundle",
            output=self.output,
            cwd=self.root,
            expected_local_name=LOCAL_NAME,
            fail=fail,
            **extra,
        )

    def _ready(self, driver: _InProcessDriver) -> _InProcessDriver:
        driver._run_id = self.run_id
        return driver

    def _driver_for(self, scene):
        """Any managed scene, with exactly the targets its own contract requires."""
        extra: dict[str, Any] = {}
        if scene.kind in SUBSCRIPTION_KINDS:
            extra["subscription"] = SUBSCRIPTION
        required = GATT_TARGET_KEYS.get(scene.kind)
        if scene.kind == "descriptor-io":
            extra["gatt"] = DESCRIPTOR_IO_GATT.copy()
        elif required is not None:
            pool = {**IO, "expected_hex": b"READ_1".hex()}
            extra["gatt"] = {key: pool[key] for key in required}
        return self._driver(scene=scene, **extra)

    def _options(self) -> dict[str, Any]:
        return {
            "timeout": 30.0,
            "deadline": time.monotonic() + 30.0,
            "observations": [],
            "require_app_authority": lambda: None,
            "fixture": None,
        }

    def _phase_view(
        self,
        driver: _InProcessDriver,
        name: str,
        projection: dict,
        *,
        advertised: str = ADVERTISED,
        ledger: str | None = None,
        values: dict | None = None,
        held: float | None = None,
        wait_any: int | None = None,
        status: str = "passed",
    ) -> dict:
        """One phase exactly as a driver publishes it: its own rows and its own reads."""
        phase = next(item for item in driver._phases if item.name == name)

        def observed_for(step: dict) -> dict:
            # A pull loop is where an advertisement is seen, so the fake puts one there: the
            # derivation reads the peer's name out of that step's observation. A background
            # step reports how long the App stayed away — that sample is the temporal claim.
            # A disjunction reports which of its conditions held; the host decides whether
            # that answer is acceptable, so the branch is the fake's to choose.
            if step.get("op") == "tapUntil":
                return {"scan-latest": advertised}
            if step.get("op") == "background":
                window = step["for"] if held is None else held
                return {"background": f"not-foreground for={float(window):.1f}s"}
            if step.get("op") == "waitAny" and wait_any is not None:
                return {"waitAny": str(wait_any)}
            if step.get("op") == "still":
                # A quiet window is a temporal claim: the receipt has to say it was sampled,
                # and for how long, or the derivation refuses it.
                return {"still": f"{step['for']}s"}
            return {}

        steps = [
            {
                "index": index,
                "step": step,
                "observed": observed_for(step),
                "seconds": 0.0,
            }
            for index, step in enumerate(driver._steps(phase))
        ]
        reads = dict(values or {})
        if driver._subscription is not None:
            rendered_sub = render_gatt_value(
                bytes.fromhex(driver._subscription["value"])
            )
            for default_key in ("notify-value", "drained-value", "probe-value"):
                reads.setdefault(default_key, rendered_sub)
        if ledger is not None:
            reads["ledger"] = ledger
        # A real lane publishes only the reads its plan asked for, so a fake that handed over
        # every value would let a derivation pass on a read the plan never performed. The
        # phase's own plan is therefore what decides which values exist here.
        wanted = {
            step["as"]
            for step in driver._steps(phase)
            if step.get("op") == "read" and type(step.get("as")) is str
        }
        reads = {name: value for name, value in reads.items() if name in wanted}
        return {
            "status": status,
            "primary_error": "" if status == "passed" else "the step failed",
            "projection": projection,
            "receipt": {
                "schema_version": 1,
                "driver": "android-scene-driver",
                "verdict": status,
                "failure": "" if status == "passed" else "the step failed",
                "steps": steps,
                "observations": reads,
            },
        }

    def _scripted(
        self,
        scene,
        projections: dict[str, dict],
        *,
        ledgers: dict[str, str] | None = None,
        values: dict[str, dict] | None = None,
        gatt: dict[str, str] | None = None,
        subscription: dict[str, str] | None = None,
        wait_any_for: dict[str, int] | None = None,
        advertised: str = ADVERTISED,
    ) -> _ScriptedDriver:
        """A scene whose every phase the App answered as the given projections say."""
        extra: dict[str, Any] = {}
        if scene.kind in SUBSCRIPTION_KINDS:
            extra["subscription"] = subscription or SUBSCRIPTION
        if gatt is not None:
            extra["gatt"] = gatt
        # One drive publishes into one directory, so a test that drives twice (a refusal and
        # an acceptance, or two capabilities) needs two of them.
        output = self.root / f"{scene.name}-{uuid.uuid4()}" / "driver"
        self.last_output = output
        driver = _ScriptedDriver(
            scene=scene,
            device=DEVICE,
            app_id="test.bundle",
            output=output,
            cwd=self.root,
            expected_local_name=LOCAL_NAME,
            results={},
            **extra,
        )
        driver.results = {
            phase.name: self._phase_view(
                driver,
                phase.name,
                projections[phase.name],
                advertised=advertised,
                ledger=(ledgers or {}).get(phase.name),
                values=(values or {}).get(phase.name),
                wait_any=(wait_any_for or {}).get(phase.name),
            )
            for phase in driver._phases
        }
        return self._ready(driver)


__all__ = [
    "ADVERTISED",
    "AUTO_CONNECT_LEDGER",
    "AUTO_CONNECT_SCENE",
    "BACKGROUND_LEDGER",
    "BACKGROUND_SCENE",
    "CANCELLATION_LEDGER_PREFIX",
    "CANCELLATION_SCENE",
    "CANCEL_CONNECT_LEDGERS",
    "CANCEL_CONNECT_SCENE",
    "CCC_DISABLE_REJECT_SCENE",
    "CCC_ENABLE_REJECT_SCENE",
    "CONNECT_FAILURE_LEDGER",
    "CONNECT_FAILURE_SCENE",
    "DESCRIPTOR_IO_GATT",
    "DESCRIPTOR_IO_LEDGER",
    "DESCRIPTOR_IO_SCENE",
    "DEVICE",
    "DISCONNECT_LEDGER",
    "DISCONNECT_SCENE",
    "FRAME",
    "GATT_TARGET_KEYS",
    "INDICATION_SCENE",
    "INVENTORY_ADOPT_LEDGER",
    "INVENTORY_ADOPT_SCENE",
    "IO",
    "IO_LEDGER",
    "IO_PROPERTIES",
    "IO_SCENE",
    "LINK_FACTS_LEDGER",
    "LINK_FACTS_SCENE",
    "LOCAL_NAME",
    "NOTIFICATION_SCENE",
    "RECOVERY_SCENE",
    "REJECT_ATT_RESULT",
    "SCAN_LEDGER",
    "SCAN_SCENE",
    "SCENES",
    "SERVICE_UUID",
    "SUBSCRIPTION",
    "SUBSCRIPTION_KINDS",
    "SUBSCRIPTION_LEDGER",
    "UNSUPPORTED_CODE",
    "WRITE_REJECT_LEDGER",
    "WRITE_REJECT_SCENE",
    "_RECOVERY_CYCLE_LEDGER",
    "Any",
    "NativeSceneDriver",
    "Path",
    "Phase",
    "SceneSemanticsMixin",
    "TemporaryDirectory",
    "_Emitter",
    "_InProcessDriver",
    "_Peer",
    "_ScriptedDriver",
    "_auto_connect_projection",
    "_background_ledger",
    "_cancel_connect_ledger",
    "_cancel_connect_projection",
    "_cancellation_ledger",
    "_cancellation_projection",
    "_ccc_disable_ledger",
    "_ccc_disable_projection",
    "_ccc_enable_ledger",
    "_ccc_enable_projection",
    "_ccc_open_projection",
    "_connect_failure_ledger",
    "_connect_failure_projection",
    "_descriptor_io_ledger",
    "_descriptor_io_projection",
    "_disconnect_ledger",
    "_disconnect_projection",
    "_dispatch_ledger",
    "_frame",
    "_inventory_adopt_projection",
    "_io_projection",
    "_io_values",
    "_ledger",
    "_ledger_from",
    "_link_facts_ledger",
    "_link_facts_projection",
    "_parked_ledger",
    "_recovery_ledger",
    "_recovery_projection",
    "_scan_projection",
    "_subscription_projection",
    "_write_reject_ledger",
    "_write_reject_projection",
    "json",
    "render_gatt_value",
    "run_status",
    "time",
    "types",
    "uuid",
]
