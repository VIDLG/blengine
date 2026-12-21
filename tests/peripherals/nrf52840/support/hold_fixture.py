"""One synthetic DirectFixture bound to the v2 fault engine, per operation family.

A hold is a statement about the *peer*: the firmware parked the exact remote request and
is waiting for the owner's decision. So the tests below never invent the state a hold is
bound to. The emulator is the firmware and the inventory is the server's own attribute
table; both answer the same objects the production fixture reads, which is what lets a
`before` value, a descriptor handle and a retired receipt be checked instead of assumed.

Nothing here opens a serial port, attests a lease or performs RF.
"""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path

from nrfix.btp.gap import GAP_DEVICE_CONNECTED, GapCommands
from nrfix.btp.gatt import (
    GattAttribute,
    GattAttributeValue,
    GattCommands,
    tester_characteristic_native_permissions,
)
from nrfix.btp.session import BtpSession
from nrfix.fixture.direct import DirectFixture
from nrfix.fixture.session import FixtureSession
from nrfix.profile import CharacteristicPlan
from nrfix.testing.direct_fixture_resources import activate_emulator
from nrfix.testing.fault_emulator import Clock, Wire

from .session_receipts import fake_attempt

ROLE = "read-write"
VALUE_HANDLE = 0x31
# The managed CCC descriptor sits between its characteristic's value and the next
# declaration, which is the ordering the real server uses and the resolver relies on.
CCC_HANDLE = 0x33
CCC_UUID = "2902"
NEXT_DECLARATION = 0x40


class Inventory:
    """The fixture-side GATT reads one hold performs, answered by the emulator.

    Both surfaces are read-only observations of the server: the attribute table and one
    value. They are recorded so a test can assert what a hold actually consulted, which is
    how "the CCC handle came from the table" differs from "the test passed a literal".
    """

    def __init__(self, wire: Wire, target: CharacteristicPlan) -> None:
        self.wire = wire
        permissions = tester_characteristic_native_permissions(target.permissions)
        self.attributes = (
            GattAttribute(0x0030, 0x01, "2803"),
            GattAttribute(VALUE_HANDLE, permissions, target.uuid),
            GattAttribute(CCC_HANDLE, 0x03, CCC_UUID),
            GattAttribute(NEXT_DECLARATION, 0x01, "2803"),
        )
        self.inventory_reads = 0
        self.value_reads: list[int] = []

    def get_attributes(self) -> tuple[GattAttribute, ...]:
        self.inventory_reads += 1
        return self.attributes

    def get_attribute_value(self, handle: int) -> GattAttributeValue:
        self.value_reads.append(handle)
        if handle == CCC_HANDLE:
            # The managed descriptor's getter reports the stored default, not the state the
            # central enabled; a test states the difference when it is the point.
            getter = self.wire.ccc_getter
            return GattAttributeValue(
                0, self.wire.ccc_value if getter is None else getter
            )
        return GattAttributeValue(0, self.wire.remote_value)


@dataclass(frozen=True)
class SyntheticHold:
    """The firmware, the fixture that owns it, and the inventory it reads."""

    wire: Wire
    fixture: DirectFixture
    inventory: Inventory


def bind_session[T: DirectFixture](
    fixture_type: type[T],
    plan: FixtureSession,
    wire: Wire,
    gatt: Inventory | GattCommands,
    handles: dict[str, int],
    *,
    connected: bool = False,
) -> T:
    """Activate on an idle controller before the central can connect."""
    fixture = object.__new__(fixture_type)
    fixture._fixture_session = plan
    fixture._profile = plan.profile_plan
    fixture._advertising_state = None
    fixture._session = BtpSession(wire)
    fixture._gatt = gatt
    fixture._gap = GapCommands(fixture._session)
    activate_emulator(fixture, handles)
    if connected:
        wire.gap(GAP_DEVICE_CONNECTED)
        fixture.drain_events()
    return fixture


def bind(
    root: Path,
    *,
    connected: bool = True,
    role: str = ROLE,
    fixture_type: type[DirectFixture] = DirectFixture,
    plan: FixtureSession | None = None,
) -> SyntheticHold:
    """One fixture whose BTP session is the synthetic v2 firmware, not a serial port.

    Use the scene's frozen plan if supplied. Otherwise create a synthetic session
    and receipt in the caller's empty directory.
    """
    if plan is None:
        plan = fake_attempt(root).plan
    target = plan.profile_plan.characteristic_for_role(role)
    wire = Wire(Clock(), "")
    wire.remote_value = target.initial_value
    inventory = Inventory(wire, target)
    fixture = bind_session(
        fixture_type, plan, wire, inventory, {role: VALUE_HANDLE}, connected=connected
    )
    return SyntheticHold(wire, fixture, inventory)
