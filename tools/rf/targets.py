"""Scene targets derived from the frozen fixture profile, never from a scene constant.

Every managed scene names the characteristic it acts on and, where it writes, the
payload it sends. Both are facts of the frozen profile: a scene that declared its own
UUID, mode or byte would be asserting something the fixture may refuse.

Nothing here touches a device, a driver or an evidence bundle. The drivers consume these
derivations; the profile stays the only source.
"""

from __future__ import annotations

from tests.peripherals.nrf52840.fixture_profile import PROPERTY_BITS, ProfileView

# Deterministic 64-byte ASCII payload (> 20-byte default ATT MTU-3 limit, fits cleanly within
# a single post-negotiation ATT PDU on both Android 248/248 and iOS 512/248).
LARGE_MTU_PAYLOAD = "0123456789abcdef" * 4


def probe_target(a: ProfileView, b: ProfileView | None = None) -> dict[str, str]:
    """Bind one probe to a read-only role and the exact names advertised by its peers."""
    read = a.characteristic_for_role("read-only")
    if (
        not a.local_name.strip()
        or not read.initial_value
        or read.properties != PROPERTY_BITS["read"]
    ):
        raise ValueError(
            "probe requires an advertised name and a readable reference value"
        )
    target = {
        "nameA": a.local_name,
        "readUuid": read.uuid,
        "expectedHex": read.initial_value.hex(),
    }
    if b is not None:
        if (
            not b.local_name.strip()
            or b.local_name == a.local_name
            or b.service_uuid == a.service_uuid
        ):
            raise ValueError("dual probe requires distinct names and services")
        if b.characteristic_for_role("read-only") != read:
            raise ValueError("dual probe read-only roles differ")
        target["nameB"] = b.local_name
    return target


def profile_subscription(
    profile: ProfileView, characteristic_role: str
) -> tuple[str, str, str]:
    characteristic = profile.characteristic_for_role(characteristic_role)
    if characteristic.properties & PROPERTY_BITS["notify"]:
        mode = "notification"
    elif characteristic.properties & PROPERTY_BITS["indicate"]:
        mode = "indication"
    else:
        raise ValueError(
            f"fixture {characteristic_role!r} characteristic is neither notifiable "
            "nor indicatable"
        )
    if not profile.notification_value:
        raise ValueError("fixture profile has no notification value to emit")
    return characteristic.uuid, mode, profile.notification_value.hex()


def subscription_target(
    profile: ProfileView, characteristic_role: str
) -> tuple[str, str, str]:
    """Derive one subscription target from the fixture profile alone."""
    return profile_subscription(profile, characteristic_role)


def _read_target(profile: ProfileView, characteristic_role: str) -> tuple[str, bytes]:
    characteristic = profile.characteristic_for_role(characteristic_role)
    if not characteristic.properties & PROPERTY_BITS["read"]:
        raise ValueError(
            f"fixture {characteristic_role!r} characteristic is not readable"
        )
    if not characteristic.initial_value:
        raise ValueError(
            f"fixture {characteristic_role!r} characteristic provisions no initial value"
        )
    return characteristic.uuid, characteristic.initial_value


def read_only_target(
    profile: ProfileView, characteristic_role: str
) -> tuple[str, bytes]:
    """Derive a read-only target and its provisioned value from the fixture profile alone."""
    return _read_target(profile, characteristic_role)


def _write_target(profile: ProfileView, characteristic_role: str) -> tuple[str, bytes]:
    characteristic = profile.characteristic_for_role(characteristic_role)
    if not characteristic.properties & PROPERTY_BITS["read"]:
        raise ValueError(
            f"fixture {characteristic_role!r} characteristic is not readable"
        )
    if not characteristic.properties & (
        PROPERTY_BITS["write"] | PROPERTY_BITS["write_without_response"]
    ):
        raise ValueError(
            f"fixture {characteristic_role!r} characteristic is not writable"
        )
    if not characteristic.initial_value:
        raise ValueError(
            f"fixture {characteristic_role!r} characteristic provisions no value length"
        )
    return characteristic.uuid, characteristic.initial_value


def read_write_target(
    profile: ProfileView, characteristic_role: str
) -> tuple[str, bytes]:
    """Derive the read/write target and its provisioned value from the profile alone."""
    return _write_target(profile, characteristic_role)


_WRITE_BYTES = b"789abcdef"


def _io_write_payload(initial_value: bytes) -> bytes:
    """A legal, printable payload of exactly the length this fixture provisions."""
    if not initial_value:
        raise ValueError("fixture provisions no value to write over")
    if len(initial_value) > 16:
        raise ValueError(
            f"fixture provisions {len(initial_value)} bytes; this scene's declared write "
            "input is bounded to 16 bytes"
        )
    payload = bytes([_WRITE_BYTES[0]]) * len(initial_value)
    if payload != initial_value:
        return payload
    for byte in _WRITE_BYTES[1:]:
        candidate = bytes([byte]) * len(initial_value)
        if candidate != initial_value:
            return candidate
    raise ValueError("fixture value leaves no printable payload that differs from it")


def _io_write_no_response_payload(initial_value: bytes, first_payload: bytes) -> bytes:
    """A second legal, printable payload distinct from both initial and first write values."""
    if not initial_value:
        raise ValueError("fixture provisions no value to write over")
    if len(initial_value) > 16:
        raise ValueError(
            f"fixture provisions {len(initial_value)} bytes; this scene's declared write "
            "input is bounded to 16 bytes"
        )
    for byte in _WRITE_BYTES:
        candidate = bytes([byte]) * len(initial_value)
        if candidate != initial_value and candidate != first_payload:
            return candidate
    raise ValueError(
        "fixture value leaves no second printable payload distinct from initial and first write"
    )


def io_target(profile: ProfileView, characteristic_role: str) -> tuple[str, bytes]:
    """The read/write target and the exact payload a scene writes to it."""
    characteristic_uuid, provisioned_value = read_write_target(
        profile, characteristic_role
    )
    return characteristic_uuid, _io_write_payload(provisioned_value)


def advertising_service_data(profile: ProfileView) -> tuple[str, bytes] | None:
    """The service-data section the fixture advertises, straight from the profile."""
    return profile.service_data


def advertising_manufacturer_data(profile: ProfileView) -> tuple[int, bytes] | None:
    """The manufacturer-data section the fixture advertises, straight from the profile."""
    return profile.manufacturer_data


SceneTargets = tuple[
    dict[str, str] | None, dict[str, str] | None, tuple[str, bytes] | None, str
]


def derive_profile_targets(profile: ProfileView, scene: object) -> SceneTargets:
    """Derive the scene targets from a frozen profile."""
    from tools.rf.driver import GATT_TARGET_KEYS, SUBSCRIPTION_KINDS

    kind = scene.kind
    role = scene.characteristic_role
    sub: dict[str, str] | None = None
    if kind in SUBSCRIPTION_KINDS:
        if role is None:
            raise ValueError("a subscription scene needs a profile role")
        target_uuid, target_mode, target_value = profile_subscription(profile, role)
        sub = {
            "uuid": target_uuid,
            "mode": target_mode,
            "value": target_value,
        }

    gatt: dict[str, str] | None = None
    required_gatt = GATT_TARGET_KEYS.get(kind)
    if required_gatt is not None:
        if role is None:
            raise ValueError(f"a {kind} scene needs a profile role")
        if kind in ("disconnect", "descriptor-io"):
            if sub is None:
                raise ValueError(f"a {kind} scene needs its subscription target")
            gatt = {"uuid": sub["uuid"]}
            if kind == "descriptor-io":
                (cud,) = profile.characteristic_for_role(role).descriptors
                initial = cud.initial_value
                gatt.update(
                    cud_uuid=cud.uuid,
                    cud_initial_hex=initial.hex(),
                    cud_write="Changed" if initial != b"Changed" else "Updated",
                )
        elif kind == "link-facts":
            target_uuid, _ = _write_target(profile, role)
            gatt = {"uuid": target_uuid, "write": LARGE_MTU_PAYLOAD}
        elif "expected_hex" in required_gatt:
            target_uuid, initial_value = _read_target(profile, role)
            gatt = {"uuid": target_uuid, "expected_hex": initial_value.hex()}
        elif "write" in required_gatt:
            target_uuid, provisioned_value = _write_target(profile, role)
            write_payload = _io_write_payload(provisioned_value)
            gatt = {"uuid": target_uuid, "write": write_payload.decode("ascii")}
            if "write_no_response" in required_gatt:
                nr_payload = _io_write_no_response_payload(
                    provisioned_value, write_payload
                )
                gatt["write_no_response"] = nr_payload.decode("ascii")
        else:
            target_uuid, _ = _write_target(profile, role)
            gatt = {"uuid": target_uuid}

    return sub, gatt, profile.service_data, profile.local_name


derive_scene_targets = derive_profile_targets


__all__ = [
    "LARGE_MTU_PAYLOAD",
    "advertising_manufacturer_data",
    "advertising_service_data",
    "derive_profile_targets",
    "derive_scene_targets",
    "io_target",
    "probe_target",
    "profile_subscription",
    "read_only_target",
    "read_write_target",
    "subscription_target",
]
