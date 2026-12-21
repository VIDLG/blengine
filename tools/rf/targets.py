"""Scene targets derived from the fixture profile, never from a scene constant.

Every managed scene has to name the characteristic it acts on and, where it writes, the
payload it sends. Both are facts of the profile the host already leased: a scene that
declared its own UUID, mode or byte would be asserting something the fixture may refuse,
and a host that could not prove which role it drove.

Nothing here touches a device, a driver or an evidence bundle. The drivers consume these
derivations; the profile stays the only source.
"""

from __future__ import annotations

from nrfix.fixture.session import FixtureSession
from nrfix.profile import PROPERTY_BITS, ProfilePlan

# Deterministic 64-byte ASCII payload (> 20-byte default ATT MTU-3 limit, fits cleanly within
# a single post-negotiation ATT PDU on both Android 248/248 and iOS 512/248).
LARGE_MTU_PAYLOAD = "0123456789abcdef" * 4


def probe_target(a: ProfilePlan, b: ProfilePlan | None = None) -> dict[str, str]:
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


def subscription_target(
    plan: FixtureSession, characteristic_role: str
) -> tuple[str, str, str]:
    """Derive one subscription target from the fixture profile alone.

    The scene never hardcodes a characteristic UUID, a mode or a payload: the
    profile is the only source. The App requests exactly the mode a characteristic
    advertises, so the mode this scene must see follows those same properties.
    """
    return profile_subscription(plan.profile_plan, characteristic_role)


def profile_subscription(
    profile: ProfilePlan, characteristic_role: str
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


def read_only_target(
    plan: FixtureSession, characteristic_role: str
) -> tuple[str, bytes]:
    """Derive a read-only target and its provisioned value from the fixture profile alone."""
    return _read_target(plan.profile_plan, characteristic_role)


def _read_target(profile: ProfilePlan, characteristic_role: str) -> tuple[str, bytes]:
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


def read_write_target(
    plan: FixtureSession, characteristic_role: str
) -> tuple[str, bytes]:
    """Derive the read/write target and its provisioned value from the profile alone.

    The scene never names a characteristic: the profile is the only source, and a role that
    is not both readable and writable is a profile defect rather than something the scene
    works around.

    The provisioned value is returned for its *length*, not as an expected reading. The
    tester stores an attribute value of one length and rejects a longer write with
    `invalid attribute length`, so the fixture — not the scene — decides how many bytes a
    legal write has. What the peer reports when read stays an observation.
    """
    return _write_target(plan.profile_plan, characteristic_role)


def _write_target(profile: ProfilePlan, characteristic_role: str) -> tuple[str, bytes]:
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


# Printable ASCII the App's write input can carry, in preference order. The payload byte is
# chosen from this set so the value written is never the value the peer already holds.
_WRITE_BYTES = b"789abcdef"


def _io_write_payload(initial_value: bytes) -> bytes:
    """A legal, printable payload of exactly the length this fixture provisions.

    The length is a fixture fact: the tester rejects a write longer than the value it
    currently holds, and a scene that chose its own length would be guessing. The byte is
    chosen to differ from the peer's provisioned value so the read-back proves that the
    write reached the peer's store rather than echoing it.
    """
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


def io_target(plan: FixtureSession, characteristic_role: str) -> tuple[str, bytes]:
    """The read/write target and the exact payload a scene writes to it.

    The characteristic is named by the profile, the write length is what the fixture
    provisions, and the bytes differ from the provisioned value so a read-back can prove the
    peer stored the write. A lane that repeated any part of this would be inventing a
    payload the fixture may refuse.
    """
    characteristic_uuid, provisioned_value = read_write_target(
        plan, characteristic_role
    )
    return characteristic_uuid, _io_write_payload(provisioned_value)


def advertising_service_data(plan: FixtureSession) -> tuple[str, bytes] | None:
    """The service-data section the fixture advertises, straight from the profile.

    A scene asserts what the peer really sent, so this is the profile's declaration rather than a
    constant in the driver — the same rule the characteristic targets follow.
    """
    return plan.profile_plan.service_data


def advertising_manufacturer_data(plan: FixtureSession) -> tuple[int, bytes] | None:
    """The manufacturer-data section the fixture advertises, straight from the profile."""
    return plan.profile_plan.manufacturer_data


SceneTargets = tuple[
    dict[str, str] | None, dict[str, str] | None, tuple[str, bytes] | None, str
]


def derive_scene_targets(plan: FixtureSession, scene: object) -> SceneTargets:
    return derive_profile_targets(plan.profile_plan, scene)


def derive_profile_targets(profile: ProfilePlan, scene: object) -> SceneTargets:
    """Derive the same targets for a managed session and a frozen native profile."""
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


__all__ = [
    "LARGE_MTU_PAYLOAD",
    "advertising_manufacturer_data",
    "advertising_service_data",
    "derive_profile_targets",
    "derive_scene_targets",
    "io_target",
    "read_only_target",
    "read_write_target",
    "subscription_target",
]
