"""Read-only inputs and common facts from the App's phase-local receipts."""

from __future__ import annotations

import re
from collections.abc import Mapping
from dataclasses import dataclass
from typing import Any

PhaseResult = Mapping[str, Any]
PhaseResults = Mapping[str, PhaseResult]
Projection = Mapping[str, Mapping[str, str]]
Target = Mapping[str, str]


GATT_VALUE_TEXT = re.compile(
    r"[0-9]{1,3} bytes \[(?:[0-9a-f]{2}(?: [0-9a-f]{2})*(?: …)?)?\]"
)
_ATT_IDENTITY = re.compile(r"[A-Za-z]+/([^/\s]+)")
_ATT_MARKER = re.compile(r"\[([^/\]\s:]+)/([^\]\s:]+)")


def render_gatt_value(payload: bytes) -> str:
    """The App's own rendering of one byte payload, matching `binary()` in JS/Dart/Rust."""
    shown = " ".join(f"{byte:02x}" for byte in payload[:16])
    suffix = " …" if len(payload) > 16 else ""
    return f"{len(payload)} bytes [{shown}{suffix}]"


def att_status_token(text: str) -> str | None:
    """The platform status one failure rendering carries, or None if it carries none."""
    identity = _ATT_IDENTITY.fullmatch(text)
    if identity is not None:
        return identity[1]
    marker = _ATT_MARKER.search(text)
    return marker[2] if marker is not None else None


def reading(result: PhaseResult, name: str) -> str:
    """One outcome the plan asked the App to read, as the App rendered it."""
    text = (result.get("receipt") or {}).get("observations", {}).get(name)
    if type(text) is not str or not text:
        raise RuntimeError(f"the scene receipt has no {name!r} reading")
    return text


def status_value(projection: Projection, read: str, key: str) -> str:
    frame = projection.get(read)
    if type(frame) is not dict or key not in frame:
        raise RuntimeError(f"the scene receipt has no {read}.{key}")
    return str(frame[key])


def require_fact(projection: Projection, read: str, key: str, expected: str) -> None:
    value = status_value(projection, read, key)
    if value != expected:
        raise RuntimeError(f"{read}.{key} is {value!r}, not {expected!r}")


def fact(
    projection: Projection, read: str, key: str, expected: str, observation: str
) -> str:
    require_fact(projection, read, key, expected)
    return observation


def session_start(projection: Projection) -> list[str]:
    """A fresh App reports idle; a batched run may start after the last session closed."""
    value = status_value(projection, "initial", "state")
    if value not in ("idle", "closed"):
        raise RuntimeError(f"initial.state is {value!r}, not idle/closed")
    return ["idle", fact(projection, "started", "state", "started", "started")]


def count(projection: Projection, read: str, key: str) -> int:
    frame = projection.get(read)
    if type(frame) is not dict or not str(frame.get(key, "")).isdigit():
        raise RuntimeError(f"the scene receipt has no numeric {read}.{key}")
    return int(str(frame[key]))


@dataclass(frozen=True, kw_only=True)
class SceneReadings:
    """The App's answers and the peer they must identify, without any driver authority."""

    phases: PhaseResults
    first_phase: str
    expected_local_name: str
    service_filter: str | None
    expected_service_data: tuple[str, bytes] | None
    expected_manufacturer_data: tuple[int, bytes] | None

    @property
    def first(self) -> PhaseResult:
        return self.phases[self.first_phase]

    def value_read(self, result: PhaseResult, name: str, characteristic: str) -> str:
        """Refuse another characteristic's bytes or a write receipt in place of a value."""
        text = reading(result, name)
        prefix = characteristic.casefold() + ": "
        if not text.casefold().startswith(prefix):
            raise RuntimeError(
                f"the {name} reading names another characteristic: {text!r}"
            )
        payload = text[len(prefix) :]
        if not GATT_VALUE_TEXT.fullmatch(payload):
            raise RuntimeError(f"the {name} reading is not a value rendering: {text!r}")
        return payload

    def require_notify_value(
        self, result: PhaseResult, name: str, expected_hex: str
    ) -> None:
        actual = reading(result, name).strip()
        expected = render_gatt_value(bytes.fromhex(expected_hex))
        if actual != expected:
            raise RuntimeError(
                f"the {name} notification payload does not match expected bytes: "
                f"{actual!r} != {expected!r}"
            )

    def scan_facts(self, result: PhaseResult, *, require_clean_scan: bool) -> list[str]:
        projection = result["projection"]
        observed = session_start(projection)
        observed.append(fact(projection, "scanning", "scan", "running", "scan:running"))
        if require_clean_scan:
            require_fact(projection, "scanning", "failure", "none")
        observed.append(self.advertisement(result))
        observed.append(fact(projection, "stopped", "scan", "stopped", "scan:stopped"))
        return observed

    def connected_facts(
        self, result: PhaseResult, *, require_clean_scan: bool = False
    ) -> list[str]:
        observed = self.scan_facts(result, require_clean_scan=require_clean_scan)
        observed.append(
            fact(result["projection"], "linked", "link", "connected", "link:connected")
        )
        return observed

    def live_facts(
        self, opened: PhaseResult, *, require_clean_scan: bool = False
    ) -> tuple[list[str], list[str]]:
        """Each scene must still check the properties its own operation requires."""
        projection = opened["projection"]
        observed = self.connected_facts(opened, require_clean_scan=require_clean_scan)
        observed.append(fact(projection, "topology", "gatt", "ready", "gatt:ready"))
        require_fact(projection, "topology", "gattMatch", "one")
        return observed, status_value(projection, "topology", "gattProps").split(",")

    def readable_facts(
        self, opened: PhaseResult, gatt: Target
    ) -> tuple[list[str], list[str]]:
        observed, properties = self.live_facts(opened)
        if "read" not in properties:
            raise RuntimeError(
                f"the declared {gatt['uuid']} is not readable: {properties}"
            )
        return observed, properties

    def advertisement(self, result: PhaseResult) -> str:
        for step in result["receipt"]["steps"]:
            if (step.get("step") or {}).get("op") != "tapUntil":
                continue
            seen = str((step.get("observed") or {}).get("scan-latest", ""))
            if "exists label=" not in seen:
                continue
            if f'name="{self.expected_local_name}"' not in seen:
                raise RuntimeError(
                    "the advertisement this scene matched does not name the fixture: "
                    + seen[:200]
                )
            rssi_match = re.search(r"rssi=(-?[0-9]{1,4})\b", seen)
            if rssi_match is None or not (-127 <= int(rssi_match.group(1)) < 0):
                raise RuntimeError(
                    "the matched advertisement carries an unusable RSSI: " + seen[:200]
                )
            if "connectable=true" not in seen:
                raise RuntimeError(
                    "the matched advertisement is not connectable: " + seen[:200]
                )
            if self.service_filter is not None and (
                "services=" not in seen
                or self.service_filter.lower() not in seen.lower()
            ):
                raise RuntimeError(
                    f"the matched advertisement does not advertise service "
                    f"{self.service_filter}: " + seen[:200]
                )
            self._require_service_data(seen)
            self._require_manufacturer_data(seen)
            return "scan:advertisement-matched"
        raise RuntimeError("the scene never rendered an advertisement")

    def _require_service_data(self, seen: str) -> None:
        """The service-data section the profile declared, as the App rendered it."""
        if self.expected_service_data is None:
            return
        uuid, payload = self.expected_service_data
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
        if self.expected_manufacturer_data is None:
            return
        company_id, payload = self.expected_manufacturer_data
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
