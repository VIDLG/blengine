"""Pure selector and receipt checks for Dashboard scenes."""

from __future__ import annotations

from typing import Any

from . import receipts

Document = dict[str, Any]


def display_value(payload: bytes) -> str:
    """Match the Dashboard's describeValue for printable and binary values."""
    value = payload.hex(" ")
    if payload.isascii() and payload.decode().isprintable():
        return f'"{payload.decode()}" ({value})'
    return value


def tap(text: str, within: str, selector: str) -> Document:
    return {"op": "tap", "text": text, "within": within, "within_text": selector}


def connect(name: str) -> Document:
    return tap("Connect", "advertisement", name)


def read_taps(
    steps: list[Document], uuid: str, payload: bytes, labels: tuple[str, ...]
) -> list[Document]:
    """Each Read must be followed by its value wait and the corresponding named read."""
    selector = uuid.split("-")[0]
    expected = tap("Read", "characteristic", selector)
    indices = [i for i, step in enumerate(steps) if step.get("text") == "Read"]
    for i, label in zip(indices, labels, strict=True):
        if (
            steps[i] != expected
            or i + 2 >= len(steps)
            or steps[i + 1].get("op") != "wait"
            or steps[i + 1].get("id") != "characteristic"
            or steps[i + 1].get("contains") != payload.hex(" ")
            or steps[i + 2]
            != {"op": "read", "id": "characteristic", "contains": selector, "as": label}
        ):
            raise ValueError("unexpected Dashboard read selectors")
    return [steps[i] for i in indices]


def validate_pair(
    plan: Document,
    *,
    name_a: str,
    name_b: str | None,
    discovery_uuid: str | None,
    read_uuid: str,
    payload: bytes,
) -> list[str]:
    """Check the static template before any edits. A single-link caller binds only A."""
    steps = plan["steps"]

    def nodes(op: str, element: str) -> list[Document]:
        return [s for s in steps if s.get("op") == op and s.get("id") == element]

    names = [s.get("contains") for s in nodes("wait", "advertisement")]
    if (
        plan.get("scene") != "radio-two-links"
        or len(names) != 2
        or not all(isinstance(name, str) and name.strip() for name in names)
        or names[0] != name_a
        or names[0] == names[1]
        or (name_b is None) != (discovery_uuid is None)
        or (name_b is not None and names[1] != name_b)
        or [s for s in steps if s.get("text") == "Connect"]
        != [connect(name) for name in names]
    ):
        raise ValueError("unexpected Dashboard peer selectors")
    labels = ("first_value", "surviving_value")
    read_taps(steps, read_uuid, payload, labels)
    if tuple(s.get("as") for s in nodes("read", "characteristic")) != labels:
        raise ValueError("unexpected Dashboard read labels")
    if discovery_uuid is not None:
        waits = nodes("wait", "characteristic")
        found = [s["contains"] for s in waits if "contains" in s]
        value = payload.hex(" ")
        expected = [discovery_uuid[:4], read_uuid.split("-")[0], value, value]
        if not discovery_uuid or found != expected:
            raise ValueError("unexpected Dashboard discovery selectors")
    return names


def require_completion(
    plan: Document, receipt: Document, driver: str, *, mode: str
) -> None:
    steps = plan["steps"]
    records = receipts.steps(receipt)
    if (
        not records
        or len(records) != len(steps)
        or receipts.driver(receipt) != driver
        or receipts.scene(receipt) != plan["scene"]
        or receipt.get("run_id") != plan["run_id"]
        or receipt.get("mode") != mode
        or receipts.verdict(receipt) != "passed"
        or receipt.get("failure") is not None
    ):
        raise RuntimeError("failed or mismatched Dashboard receipt")
    for i, (step, record) in enumerate(zip(steps, records, strict=True)):
        if (
            not isinstance(record, dict)
            or not isinstance(record.get("step"), dict)
            or type(record.get("index")) is not int
            or record["index"] != i
            or record.get("ok") is not True
            or record.get("failure") is not None
            or record.get("op") != step["op"]
        ):
            raise RuntimeError(f"invalid Dashboard step {i}")
        echo = record["step"]
        # Serde expands omitted options and the read flag on round trip.
        if mode == "dashboard":
            echo = {k: v for k, v in echo.items() if v is not None}
            if step["op"] == "read" and echo.get("optional") is False:
                del echo["optional"]
            matches = echo == step
        else:
            if step["op"] == "tapUntil":
                echo = dict(
                    echo,
                    until={k: v for k, v in echo["until"].items() if v is not None},
                )
            matches = all(echo.get(k) == v for k, v in step.items())
        if not matches:
            raise RuntimeError(f"Dashboard step {i} differs from plan")
    resources = receipt.get(receipts.KEYS.resources)
    required = {"callbacks", "connections", "pending_io", "peripherals"}
    if (
        not isinstance(resources, dict)
        or not required <= resources.keys()
        or any(type(n) is not int or n != 0 for n in resources.values())
    ):
        raise RuntimeError("missing or nonzero Dashboard resources")


def require_read(record: Document, seen: Document) -> list[str]:
    """Bind a completed read's summary to exactly one matching raw Dashboard row."""
    step = record["step"]
    observed = record.get("observed")
    texts = observed.get("texts") if isinstance(observed, dict) else None
    selector = step.get("contains") or ""
    if (
        not isinstance(texts, list)
        or not all(isinstance(text, str) for text in texts)
        or [text for text in texts if selector in text] != [seen.get(step["as"])]
    ):
        raise RuntimeError(f"missing or ambiguous Dashboard read on {step['as']}")
    return texts


def require_read_only(
    seen: Document, label: str, uuid: str, payload: bytes | None
) -> None:
    """With no value, the space preceding the Read button is still visible."""
    row = f"char {uuid} read"
    if payload is not None:
        row += f" {display_value(payload)}"
    button = " Read" if payload is None else "Read"
    if seen.get(label) not in (row, row + button):
        raise RuntimeError(f"unexpected read-only value on {label}")


def _require_probe_observation(record: Document, seen: Document) -> None:
    step = record["step"]
    raw = record.get("observed")
    if step["op"] == "handoff":
        if (
            not isinstance(raw, dict)
            or raw.get("action") != step["action"]
            or raw.get("acknowledged") is not True
        ):
            raise RuntimeError(
                "missing or mismatched Dashboard handoff acknowledgement"
            )
        return
    if step["op"] != "read":
        return

    texts = raw.get("texts") if isinstance(raw, dict) else None
    if (
        not isinstance(texts, list)
        or not texts
        or not all(isinstance(text, str) for text in texts)
        or raw.get("found") is not True
        or type(raw.get("count")) is not int
        or raw["count"] != len(texts)
        or raw.get("text") != "\n".join(texts)
    ):
        raise RuntimeError("inconsistent Dashboard read observation")

    # Step::Read projects the joined text only for unfiltered queries. A
    # characteristic selector projects the matching node checked by require_read.
    if step.get("contains") is not None:
        return
    if raw["text"] != seen.get(step["as"]):
        raise RuntimeError("Dashboard read differs from its summary")
    if step["id"] == "connection" and len(texts) != 1:
        raise RuntimeError("ambiguous Dashboard connection")
    if step["id"] == "connection-tab":
        # The plan taps the first tab to return to A. Connection labels may
        # include bond, RSSI or MTU details after the identifier.
        links = (seen["first_link"], seen["second_link"])
        if (
            len(texts) != 2
            or texts[0] == texts[1]
            or any(
                link.split(maxsplit=2)[:2] != ["connection", tab]
                for link, tab in zip(links, texts, strict=True)
            )
        ):
            raise RuntimeError("Dashboard tabs do not identify A and B")


def verify_pair(
    plan: Document, receipt: Document, driver: str, uuid: str, payload: bytes
) -> Document:
    """Require exact readbacks and bind the mobile probes to their App observations."""
    require_completion(plan, receipt, driver, mode="dashboard")
    seen = receipts.observations(receipt)
    if not seen:
        raise RuntimeError("missing Dashboard observations")
    a, b = seen.get("first_link"), seen.get("second_link")
    if not (
        isinstance(a, str)
        and isinstance(b, str)
        and a.strip()
        and b.strip()
        and a.strip() != b.strip()
        and b == seen.get("surviving_link")
    ):
        raise RuntimeError("expected distinct links and B surviving A")
    for key in ("first_value", "surviving_value"):
        require_read_only(seen, key, uuid, payload)
    # Desktop peer loss uses one-way fixture markers with separate coordination proof.
    mobile_probe = plan["scene"] in ("radio-two-links", "dual-att-progress")
    for record in receipt["steps"]:
        if record["op"] == "read" and record["step"]["id"] == "characteristic":
            require_read(record, seen)
        if mobile_probe:
            _require_probe_observation(record, seen)
    return seen
