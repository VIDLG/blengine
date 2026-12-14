"""Synthetic nRF52840 cancellation marker samples; never hardware or RF evidence."""

from __future__ import annotations

from tests.peripherals.nrftest_fixture.profile import multifunction_profile

from tests.peripherals.nrf52840 import cancellation_control as control_api

SERVICE = multifunction_profile("a").service_uuid

MARKERS = [
    "rf:listener:registered-before-initialize",
    "rf:step:initialize:passed:commandId=9001:adapterState=PoweredOn:scanAuthorization=Authorized",
    "rf:step:scan-start:passed:startCommandId=9002:scanSessionId=9004",
    f"rf:step:advertisement:passed:scanSessionId=9004:peripheralId=42:localName=missing:filterServiceUuid={SERVICE}:payloadAdvertisedServices=none:payloadContainsFilterUuid=false",
    "rf:step:scan-stop:passed:stopCommandId=9003:scanSessionId=9004:requested=true",
    "rf:step:silence:passed:scanSessionId=9004:observationMs=2000",
    "rf:step:close:passed:probe-closed=true:listener-removed=true",
    f"rf:passed:filterServiceUuid={SERVICE}:payloadAdvertisedServices=none:payloadContainsFilterUuid=false:scanSessionId=9004:peripheralId=42:startCommandId=9002:stopCommandId=9003",
]


def log(markers: list[str]) -> str:
    return "\n".join(f"BLENG_RF_RUNTIME {marker}" for marker in markers)


GATT_MARKERS = [
    *MARKERS[:-2],
    f"rf:step:connecting:passed:commandId=9005:connectionId=9007:peripheralId=42:serviceUuid={SERVICE}",
    f"rf:step:connected:passed:commandId=9005:connectionId=9007:peripheralId=42:serviceUuid={SERVICE}",
    f"rf:step:gatt-discovery:passed:commandId=9008:connectionId=9007:peripheralId=42:serviceUuid={SERVICE}:gattSessionId=9009:requestedGattSessionId=9009:serviceCount=1:discoveredServiceCount=2:characteristicCount=5:descriptorCount=2",
    f"rf:step:disconnected:passed:commandId=9006:connectionId=9007:peripheralId=42:serviceUuid={SERVICE}",
    f"rf:step:connection-silence:passed:connectionId=9007:peripheralId=42:serviceUuid={SERVICE}:observationMs=1000",
    MARKERS[-2],
    f"rf-gatt:passed:serviceUuid={SERVICE}:peripheralId=42:connectionId=9007:connectCommandId=9005:gattCommandId=9008:disconnectCommandId=9006:scanSessionId=9004",
]

CANCELLATION_EVENTS = "rf-cancellation:event:kind=characteristicRead|commandCompleted|commandCompleted|characteristicRead|commandCompleted:commandId=9027|9027|9028|9029|9029:connectionId=9007|none|none|9007|none:gattSessionId=9009|none|none|9009|none:characteristicId=51|none|none|51|none:error=ok|ok|cancelled|ok|ok:value=00|none|none|10|none"

CANCELLATION_MARKERS = [
    *GATT_MARKERS[:9],
    "rf:step:cancellation-active-rejection:passed:targetCommandId=9027:category=operation_not_cancellable",
    "rf:step:cancellation-queued-accepted:passed:targetCommandId=9028",
    "rf:step:cancellation-terminal:passed:commandId=9028:error=cancelled",
    "rf:step:cancellation-active-completion:passed:commandId=9027",
    "rf:step:cancellation-late-silence:passed:commandId=9028:observationMs=1000",
    "rf:step:cancellation-unknown-target:passed:targetCommandId=9030:category=operation_not_found",
    "rf:step:cancellation-completed-target:passed:targetCommandId=9027:category=operation_not_found",
    "rf:step:cancellation-recovery:passed:commandId=9029",
    *GATT_MARKERS[9:-1],
    CANCELLATION_EVENTS,
    f"rf-cancellation:passed:serviceUuid={SERVICE}:peripheralId=42:connectionId=9007:connectCommandId=9005:gattCommandId=9008:disconnectCommandId=9006:scanSessionId=9004",
]


def controlled_markers(markers: list[str], control: control_api.Control) -> list[str]:
    """Upgrade the historical JS ledger fixture to the held-read protocol."""
    result = [control.marker("listener", "registered")]
    source_ledger = next(
        line for line in markers if line.startswith("rf-cancellation:event:")
    )
    fields = []
    for field in source_ledger.split(":")[2:]:
        name, values = field.split("=", 1)
        items = values.split("|")
        if name == "value":
            items[3] = "00"
        fields.append(name + "=" + "|".join(items[index] for index in (2, 0, 1, 3, 4)))
    ledger = "rf-cancellation:event:" + ":".join(fields)
    for line in markers:
        if line.startswith("rf-cancellation:event:"):
            continue
        if line.startswith("rf:step:close:"):
            result.append(ledger)
        result.append(line)
        if line.startswith("rf:step:gatt-discovery:"):
            result.extend(
                [
                    control.marker("ready", "arm"),
                    control.marker("observed", "armed"),
                    control.marker("ready", "read-dispatched"),
                    control.marker("observed", "held"),
                ]
            )
        if line.startswith("rf:step:cancellation-terminal:"):
            result.extend(
                [
                    control.marker("ready", "release"),
                    control.marker("observed", "released"),
                ]
            )
    return result
