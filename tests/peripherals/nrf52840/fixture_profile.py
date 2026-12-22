"""Canonical profile metadata loader for Layer 2 Python RF orchestration.

Prefers pure-Rust PyO3 ``nrfix.load_profile`` when installed, falling back cleanly
to strict JSON parsing of the frozen repository profile files.
"""

from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path

PROFILES_DIR = Path(__file__).resolve().parent / "firmware/profiles"

# Standard Bluetooth Core Spec Vol 3 Part G §3.3.1.1 characteristic property bitmask.
PROPERTY_BITS: dict[str, int] = {
    "read": 0x02,
    "write_without_response": 0x04,
    "write": 0x08,
    "notify": 0x10,
    "indicate": 0x20,
}


def _encode_properties(names: list[str]) -> int:
    bits = 0
    for name in names:
        if name not in PROPERTY_BITS:
            raise ValueError(f"unsupported characteristic property: {name!r}")
        bits |= PROPERTY_BITS[name]
    return bits


@dataclass(frozen=True)
class DescriptorView:
    uuid: str
    properties: int
    initial_value: bytes


@dataclass(frozen=True)
class CharacteristicView:
    role: str
    uuid: str
    properties: int
    initial_value: bytes
    descriptors: tuple[DescriptorView, ...] = ()


@dataclass(frozen=True)
class ProfileView:
    profile_id: str
    local_name: str
    primary_service_uuid: str
    notification_value: bytes
    characteristics: tuple[CharacteristicView, ...]
    service_data: tuple[str, bytes] | None = None
    manufacturer_data: tuple[int, bytes] | None = None

    @property
    def service_uuid(self) -> str:
        return self.primary_service_uuid

    def characteristic_for_role(self, role: str) -> CharacteristicView:
        for ch in self.characteristics:
            if ch.role == role:
                return ch
        raise KeyError(f"missing profile role: {role}")


def load_slot_profile(slot: str) -> ProfileView:
    """Load frozen multifunction profile for slot ``'a'`` or ``'b'``."""
    if slot not in ("a", "b"):
        raise ValueError(f"expected slot 'a' or 'b', got {slot!r}")
    return load_profile_view(PROFILES_DIR / f"multifunction-rf-v2-{slot}.json")


def _parse_advertising_extras(
    raw_doc: dict,
) -> tuple[tuple[str, bytes] | None, tuple[int, bytes] | None]:
    adv = raw_doc.get("advertising", {})
    svc_raw = adv.get("service_data")
    service_data: tuple[str, bytes] | None = None
    if isinstance(svc_raw, dict) and svc_raw.get("uuid") and svc_raw.get("payload_hex"):
        service_data = (
            str(svc_raw["uuid"]).lower(),
            bytes.fromhex(svc_raw["payload_hex"]),
        )
    mfg_raw = adv.get("manufacturer_data")
    manufacturer_data: tuple[int, bytes] | None = None
    if (
        isinstance(mfg_raw, dict)
        and mfg_raw.get("company_id") is not None
        and mfg_raw.get("payload_hex")
    ):
        manufacturer_data = (
            int(mfg_raw["company_id"]),
            bytes.fromhex(mfg_raw["payload_hex"]),
        )
    return service_data, manufacturer_data


def load_profile_view(path: Path, *, allow_historical: bool = False) -> ProfileView:
    """Load profile metadata via pure-Rust PyO3 ``nrfix.load_profile`` or strict JSON."""
    raw_doc = json.loads(path.read_text(encoding="utf-8"))
    service_data, manufacturer_data = _parse_advertising_extras(raw_doc)
    loader = None
    if not allow_historical:
        try:
            import nrfix

            loader = getattr(nrfix, "load_profile", None)
        except ImportError:
            loader = None
    if callable(loader):
        doc = loader(path)
        chars = tuple(
            CharacteristicView(
                role=c["role"],
                uuid=c["uuid"],
                properties=int(c["properties"]),
                initial_value=bytes.fromhex(c["initial_value_hex"]),
                descriptors=tuple(
                    DescriptorView(
                        uuid=d["uuid"],
                        properties=int(d["properties"]),
                        initial_value=bytes.fromhex(d["initial_value_hex"]),
                    )
                    for d in c.get("descriptors", ())
                ),
            )
            for c in doc["characteristics"]
        )
        return ProfileView(
            profile_id=doc["profile_id"],
            local_name=doc["local_name"],
            primary_service_uuid=doc["primary_service_uuid"],
            notification_value=bytes.fromhex(doc["notification_value_hex"]),
            characteristics=chars,
            service_data=service_data,
            manufacturer_data=manufacturer_data,
        )

    service = raw_doc["services"][0]
    chars = tuple(
        CharacteristicView(
            role=c["role"],
            uuid=c["uuid"].lower(),
            properties=_encode_properties(c["properties"]),
            initial_value=bytes.fromhex(c["initial_value_hex"]),
            descriptors=tuple(
                DescriptorView(
                    uuid=d["uuid"].lower(),
                    properties=_encode_properties(d["properties"]),
                    initial_value=bytes.fromhex(d["initial_value_hex"]),
                )
                for d in c.get("descriptors", ())
            ),
        )
        for c in service["characteristics"]
    )
    return ProfileView(
        profile_id=raw_doc["profile_id"],
        local_name=raw_doc["advertising"]["local_name"],
        primary_service_uuid=service["uuid"].lower(),
        notification_value=bytes.fromhex(raw_doc["notification_value_hex"]),
        characteristics=chars,
        service_data=service_data,
        manufacturer_data=manufacturer_data,
    )
