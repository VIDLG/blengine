"""Scenario-to-GATT provisioning plan for the nRF BTP provider."""

from __future__ import annotations

import json
import uuid
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .btp_commands import BtpCommandError
from .gatt_commands import GattCommands

PROPERTY_BITS = {
    "read": 1 << 1,
    "write_without_response": 1 << 2,
    "write": 1 << 3,
    "notify": 1 << 4,
    "indicate": 1 << 5,
}
PERMISSION_READ = 1 << 0
PERMISSION_WRITE = 1 << 1

PRIMARY_SERVICE = 0
CCC_UUID = "2902"
_BT_BASE_SUFFIX = "-0000-1000-8000-00805f9b34fb"


def _btp_uuid(value: str) -> str:
    """Use 16-bit short form for Bluetooth Base UUIDs so BTP matches `get_attributes()`."""
    lower = value.casefold()
    if (
        len(lower) == 36
        and lower.startswith("0000")
        and lower.endswith(_BT_BASE_SUFFIX)
    ):
        return lower[4:8]
    return lower


class ProfileError(ValueError):
    """Raised when a scenario cannot be represented by the nRF fixture."""


@dataclass(frozen=True)
class DescriptorPlan:
    uuid: str
    permissions: int
    initial_value: bytes


@dataclass(frozen=True)
class CharacteristicPlan:
    role: str
    uuid: str
    properties: int
    permissions: int
    initial_value: bytes
    requires_ccc: bool
    descriptors: tuple[DescriptorPlan, ...] = ()


@dataclass(frozen=True)
class ProfilePlan:
    profile_id: str
    local_name: str
    service_uuid: str
    notification_value: bytes
    characteristics: tuple[CharacteristicPlan, ...]
    require_local_name: bool = False
    #: One manufacturer-specific AD section, as ``(company_id, payload)``. Absent means the
    #: advertisement carries none, which is what a scanner's manufacturer predicate then reports.
    manufacturer_data: tuple[int, bytes] | None = None
    #: One service-data AD section, as ``(uuid, payload)``. The UUID is the scanner-visible form:
    #: a 128-bit canonical string, or a four-hex-digit vendor UUID that advertises in the 16-bit
    #: form. Absent means the advertisement carries none — a different fact from an empty payload.
    service_data: tuple[str, bytes] | None = None

    def recovery_target(self) -> RecoveryTargetSpec:
        """Project the declared profile facts needed by a recovery host.

        This is deliberately a provider-side value object, not a UniFFI record. The
        platform adapter maps it to ``ForeignRecoveryTarget`` after it has chosen
        the platform's notification mode.
        """
        updates = next(
            (
                characteristic
                for characteristic in self.characteristics
                if characteristic.role == "updates"
            ),
            None,
        )
        if updates is None:
            raise ProfileError("recovery target requires an updates characteristic")
        if not updates.requires_ccc:
            raise ProfileError(
                "recovery updates characteristic must support notifications"
            )
        if not updates.properties & PROPERTY_BITS["read"]:
            raise ProfileError("recovery updates characteristic must be readable")
        return RecoveryTargetSpec(
            service_uuid=self.service_uuid,
            characteristic_uuid=updates.uuid,
            expected_value=self.notification_value,
            scan_service_uuids=(self.service_uuid,),
            scan_name_prefix=self.local_name if self.require_local_name else None,
        )


@dataclass(frozen=True)
class RecoveryTargetSpec:
    """Provider-owned recovery facts before native FFI conversion."""

    service_uuid: str
    characteristic_uuid: str
    expected_value: bytes
    scan_service_uuids: tuple[str, ...]
    scan_name_prefix: str | None


def _hex(value: Any, *, field: str) -> bytes:
    if not isinstance(value, str):
        raise ProfileError(f"{field} must be a hex string")
    try:
        return bytes.fromhex(value)
    except ValueError as error:
        raise ProfileError(f"{field} is not valid hexadecimal") from error


def load_profile(path: Path) -> ProfilePlan:
    try:
        document = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        raise ProfileError(f"cannot read profile {path}: {error}") from error
    if document.get("schema_version") != 1:
        raise ProfileError("profile schema_version must be 1")
    services = document.get("services")
    advertising = document.get("advertising")
    if not isinstance(services, list) or len(services) != 1:
        raise ProfileError("nRF profile must contain exactly one service")
    if not isinstance(advertising, dict):
        raise ProfileError("profile advertising must be an object")
    require_local_name = advertising.get("require_local_name")
    if type(require_local_name) is not bool:
        raise ProfileError("advertising.require_local_name must be a bool")
    service = services[0]
    if not isinstance(service, dict) or not isinstance(
        service.get("characteristics"), list
    ):
        raise ProfileError("profile service must define characteristics")
    service_uuid = service.get("uuid")
    local_name = advertising.get("local_name")
    profile_id = document.get("profile_id")
    if not all(
        isinstance(value, str) and value
        for value in (profile_id, local_name, service_uuid)
    ):
        raise ProfileError("profile_id, local_name, and service uuid are required")

    notification_value = _hex(
        document.get("notification_value_hex", "ef"),
        field="notification_value_hex",
    )
    manufacturer_data = _manufacturer_data(advertising.get("manufacturer_data"))
    service_data = _service_data(advertising.get("service_data"))
    characteristics: list[CharacteristicPlan] = []
    roles: set[str] = set()
    for item in service["characteristics"]:
        if not isinstance(item, dict):
            raise ProfileError("characteristic must be an object")
        role = item.get("role")
        characteristic_uuid = item.get("uuid")
        properties = item.get("properties")
        if not isinstance(role, str) or not role or role in roles:
            raise ProfileError(
                f"characteristic role is missing or duplicated: {role!r}"
            )
        if not isinstance(characteristic_uuid, str) or not isinstance(properties, list):
            raise ProfileError(f"invalid characteristic definition for role {role}")
        try:
            property_bits = sum(PROPERTY_BITS[name] for name in properties)
        except (KeyError, TypeError) as error:
            raise ProfileError(f"unsupported properties for role {role}") from error
        permissions = 0
        if "read" in properties:
            permissions |= PERMISSION_READ
        if "write" in properties or "write_without_response" in properties:
            permissions |= PERMISSION_WRITE
        if "read_authorization" in item:
            raise ProfileError("retired AUTH_READ is not supported by live profiles")
        initial_value = _hex(
            item.get("initial_value_hex", ""), field=f"{role}.initial_value_hex"
        )
        raw_descriptors = item.get("descriptors", [])
        if not isinstance(raw_descriptors, list):
            raise ProfileError(f"{role}.descriptors must be a list")
        descriptors: list[DescriptorPlan] = []
        for desc_item in raw_descriptors:
            if not isinstance(desc_item, dict):
                raise ProfileError(f"{role}.descriptors entry must be an object")
            desc_uuid = desc_item.get("uuid")
            desc_props = desc_item.get("properties")
            if not isinstance(desc_uuid, str) or not desc_uuid:
                raise ProfileError(f"{role}.descriptors entry requires uuid")
            if not isinstance(desc_props, list) or not desc_props:
                raise ProfileError(f"{role}.descriptors entry requires properties")
            desc_perms = 0
            for prop in desc_props:
                if prop == "read":
                    desc_perms |= PERMISSION_READ
                elif prop == "write":
                    desc_perms |= PERMISSION_WRITE
                else:
                    raise ProfileError(
                        f"unsupported descriptor property for {role}: {prop!r}"
                    )
            desc_initial = _hex(
                desc_item.get("initial_value_hex", ""),
                field=f"{role}.descriptors.initial_value_hex",
            )
            descriptors.append(
                DescriptorPlan(
                    uuid=desc_uuid,
                    permissions=desc_perms,
                    initial_value=desc_initial,
                )
            )
        characteristics.append(
            CharacteristicPlan(
                role=role,
                uuid=characteristic_uuid,
                properties=property_bits,
                permissions=permissions,
                initial_value=initial_value,
                requires_ccc="notify" in properties or "indicate" in properties,
                descriptors=tuple(descriptors),
            )
        )
        roles.add(role)
    return ProfilePlan(
        profile_id,
        local_name,
        service_uuid,
        notification_value,
        tuple(characteristics),
        require_local_name,
        manufacturer_data,
        service_data,
    )


def _manufacturer_data(value: Any) -> tuple[int, bytes] | None:
    """One manufacturer-specific AD section, or ``None`` when the profile declares none.

    The section is what a scanner sees: a company identifier and a payload it cannot interpret.
    A malformed declaration is an error rather than a silently dropped section, because a scan
    that filters on it would then report nothing and look like an absent peer.
    """
    if value is None:
        return None
    if not isinstance(value, dict):
        raise ProfileError("advertising.manufacturer_data must be an object")
    unknown = set(value) - {"company_id", "payload_hex"}
    if unknown:
        raise ProfileError(
            "advertising.manufacturer_data has unknown field(s): "
            + ", ".join(sorted(unknown))
        )
    company_id = value.get("company_id")
    if type(company_id) is not int or not 0 <= company_id <= 0xFFFF:
        raise ProfileError(
            "advertising.manufacturer_data.company_id must be an integer in 0..65535"
        )
    payload = _hex(
        value.get("payload_hex", ""),
        field="advertising.manufacturer_data.payload_hex",
    )
    # One AD section is at most 255 bytes including its own type and length; the company id
    # takes two of them.
    if len(payload) > 252:
        raise ProfileError(
            "advertising.manufacturer_data.payload_hex exceeds 252 bytes"
        )
    return (company_id, payload)


def _service_data(value: Any) -> tuple[str, bytes] | None:
    """One service-data AD section, or ``None`` when the profile declares none.

    Service data is addressed by the UUID its payload belongs to. A four-hex-digit UUID
    advertises in the 16-bit form (AD type 0x16) and a full UUID in the 128-bit form (0x21); the
    short form exists because a legacy advertisement has 31 bytes total, and a fixture that also
    advertises a 128-bit service UUID has no room for a 128-bit section on top of it.
    """
    if value is None:
        return None
    if not isinstance(value, dict):
        raise ProfileError("advertising.service_data must be an object")
    unknown = set(value) - {"uuid", "payload_hex"}
    if unknown:
        raise ProfileError(
            "advertising.service_data has unknown field(s): "
            + ", ".join(sorted(unknown))
        )
    declared = value.get("uuid")
    if not isinstance(declared, str) or not declared:
        raise ProfileError("advertising.service_data.uuid is required")
    short = declared.lower().removeprefix("0x")
    if len(short) == 4:
        try:
            uuid_text = f"{int(short, 16):04x}"
        except ValueError as error:
            raise ProfileError("advertising.service_data.uuid is not hex") from error
    else:
        try:
            uuid_text = str(uuid.UUID(declared))
        except ValueError as error:
            raise ProfileError("advertising.service_data.uuid is not a UUID") from error
    payload = _hex(
        value.get("payload_hex", ""), field="advertising.service_data.payload_hex"
    )
    # One AD section is at most 255 bytes including type and length, which also bounds the whole
    # legacy advertisement; the host fails before the controller does.
    if len(payload) > 238:
        raise ProfileError("advertising.service_data.payload_hex exceeds 238 bytes")
    return (uuid_text, payload)


def _canonical_attribute_uuid(value: bytes) -> str:
    if len(value) == 2:
        return f"0000{value[::-1].hex()}-0000-1000-8000-00805f9b34fb"
    if len(value) == 16:
        return str(uuid.UUID(bytes=value[::-1]))
    raise ProfileError(f"unsupported service declaration UUID length: {len(value)}")


def _target_service_handles(
    commands: GattCommands, attributes: tuple[Any, ...], service_uuid: str
) -> tuple[int, ...]:
    handles: list[int] = []
    for attribute in attributes:
        if attribute.uuid.casefold() not in {"2800", "2801"}:
            continue
        try:
            value = commands.get_attribute_value(attribute.handle).value
        except BtpCommandError as error:
            raise ProfileError(
                f"cannot inspect existing service declaration at handle {attribute.handle}"
            ) from error
        if _canonical_attribute_uuid(value) == service_uuid.casefold():
            handles.append(attribute.handle)
    return tuple(handles)


def provision(commands: GattCommands, profile: ProfilePlan) -> dict[str, int]:
    """Provision or attach one fixed profile and return role-to-handle mappings.

    A resident nRF GATT database survives the host process. Never append a profile
    when its root service already exists with a different or incomplete topology.
    """
    try:
        existing = commands.get_attributes()
    except BtpCommandError:
        existing = ()
    target_services = _target_service_handles(commands, existing, profile.service_uuid)
    if len(target_services) > 1:
        raise ProfileError(
            f"profile root service {profile.service_uuid} appears {len(target_services)} times; "
            """remove stale services or reset the dynamic GATT database before retrying"""
        )
    normalized_existing = {
        attribute.uuid.casefold(): attribute.handle for attribute in existing
    }
    complete_characteristics = all(
        characteristic.uuid.casefold() in normalized_existing
        and all(
            _btp_uuid(descriptor.uuid) in normalized_existing
            or descriptor.uuid.casefold() in normalized_existing
            for descriptor in characteristic.descriptors
        )
        for characteristic in profile.characteristics
    )
    if target_services and not complete_characteristics:
        raise ProfileError(
            f"profile root service {profile.service_uuid} has an incomplete characteristic topology; "
            """refusing to append a duplicate service"""
        )
    if complete_characteristics:
        role_handles = {
            characteristic.role: normalized_existing[characteristic.uuid.casefold()]
            for characteristic in profile.characteristics
        }
        for characteristic in profile.characteristics:
            commands.set_value(
                role_handles[characteristic.role], characteristic.initial_value
            )
            for descriptor in characteristic.descriptors:
                desc_handle = (
                    normalized_existing.get(_btp_uuid(descriptor.uuid))
                    or normalized_existing[descriptor.uuid.casefold()]
                )
                commands.set_value(desc_handle, descriptor.initial_value)
        return role_handles

    commands.add_service(PRIMARY_SERVICE, profile.service_uuid)
    for characteristic in profile.characteristics:
        commands.add_characteristic(
            0,
            characteristic.properties,
            characteristic.permissions,
            characteristic.uuid,
        )
        try:
            commands.set_value(0, characteristic.initial_value)
        except BtpCommandError as error:
            raise ProfileError(
                f"failed to initialize role {characteristic.role} "
                f"({characteristic.uuid}): {error}"
            ) from error
        if characteristic.requires_ccc:
            commands.add_descriptor(0, PERMISSION_READ | PERMISSION_WRITE, CCC_UUID)
        for descriptor in characteristic.descriptors:
            commands.add_descriptor(
                0, descriptor.permissions, _btp_uuid(descriptor.uuid)
            )
            try:
                commands.set_value(0, descriptor.initial_value)
            except BtpCommandError as error:
                raise ProfileError(
                    f"failed to initialize descriptor {descriptor.uuid} on {characteristic.role}: {error}"
                ) from error
    commands.start_server()
    attributes = commands.get_attributes()
    normalized = {
        attribute.uuid.casefold(): attribute.handle for attribute in attributes
    }
    missing = [
        characteristic.uuid
        for characteristic in profile.characteristics
        if characteristic.uuid.casefold() not in normalized
    ]
    if missing:
        raise ProfileError(
            f"profile characteristics missing from GATT database: {missing}"
        )
    return {
        characteristic.role: normalized[characteristic.uuid.casefold()]
        for characteristic in profile.characteristics
    }
