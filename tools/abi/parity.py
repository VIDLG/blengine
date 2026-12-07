"""Mechanical parity between the React Native capability surface and the Tauri command surface.

Both adapters expose the same BLE operations in the same word order (`begin_scan` / `beginScan`,
`wait_operation` / `wait`), but they are two different bridges: ubrn hands back a capability
object, a Tauri webview gets a command name and an id. Keeping them aligned by hand has already
drifted once (see `docs/testing/reports/2026-11/2026-11-29-tauri-rn-operation-parity.md`), so this module
holds the mapping as data and a test fails when either side gains something the table does not
name.

The table is the review artifact. Adding an operation is one row here plus the code in both
adapters; deleting one removes its rows in the same change.
"""

from __future__ import annotations

import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RN_SPECS = ROOT / "integrations" / "react-native-bleng" / "specs"
TAURI_COMMANDS = ROOT / "integrations" / "tauri-plugin-bleng" / "commands.txt"
FLUTTER_FACADE = ROOT / "integrations" / "flutter-bleng" / "lib" / "src" / "facade"

#: `Interface.method` → Tauri command, where the snake_case of the method *is* the command.
ALIGNED = {
    "BlengCentral.initialize": "initialize",
    "BlengCentral.beginScan": "begin_scan",
    "BlengCentral.beginCompanionPresence": "begin_companion_presence",
    "BlengCentral.beginDeviceQuery": "begin_device_query",
    "BlengCentral.adoptPeripheral": "adopt_peripheral",
    "BlengCentral.adoptPlatform": "adopt_platform",
    "BlengConnection.beginDisconnect": "begin_disconnect",
    "BlengConnection.beginDiscoverGatt": "begin_discover_gatt",
    "BlengConnection.beginReadRssi": "begin_read_rssi",
    "BlengConnection.beginRequestMtu": "begin_request_mtu",
    "BlengConnection.beginQueryMtu": "begin_query_mtu",
    "BlengConnection.beginSetConnectionPriority": "begin_set_connection_priority",
    "BlengConnection.beginBond": "begin_bond",
    "BlengConnection.beginRemoveBond": "begin_remove_bond",
    "BlengConnection.beginGattCacheRefresh": "begin_gatt_cache_refresh",
    "BlengGattCharacteristic.beginSubscription": "begin_subscription",
    "BlengPeripheral.beginConnect": "begin_connect",
    "BlengPeripheral.beginAutoConnect": "begin_auto_connect",
}

#: `Interface.method` → `(command, why the names differ)`.
#:
#: Every entry is a rename the two surfaces agreed on, not a mapping to hide a gap: the RN method
#: names a capability object's own verb, the Tauri command has to say which capability it acts on
#: (or is one of the shared terminal commands).
RENAMED = {
    "BlengCentral.close": (
        "shutdown",
        "RN closes a capability; the webview retires the owner explicitly and gets the resource snapshot",
    ),
    "BlengCentral.beginAdapterObservation": (
        "adapter_next",
        "the observation lane has no begin on the webview: the cursor is opened by initialize/status",
    ),
    "BlengAdapterObservation.nextEvent": (
        "adapter_next",
        "the lane is one pull command",
    ),
    "BlengCompanionPresence.nextEvent": (
        "companion_presence_next",
        "the lane is one pull command",
    ),
    "BlengScan.nextEvent": ("scan_next", "the lane is one pull command"),
    "BlengSubscription.nextEvent": (
        "subscription_next",
        "the lane is one pull command",
    ),
    "BlengConnection.awaitEnd": (
        "connection_end",
        "a link's retained end is a pull the webview can take late (a reload still learns it)",
    ),
    "BlengBond.nextState": ("bond_next", "bond progress is a lane pull"),
    "BlengConnect.wait": (
        "wait_connect",
        "the connect lane must be installed by the same call",
    ),
    "BlengConnect.cancel": (
        "cancel_operation",
        "one shared cancel for every submission",
    ),
    "BlengScan.beginStop": (
        "begin_scan_stop",
        "the command names the capability it stops; the RN capability already is the scan",
    ),
    "BlengScan.detach": (
        "detach_scan",
        "the command names the local observation lane it detaches; the RN capability already is the scan",
    ),
    "BlengSubscription.beginDisable": (
        "begin_disable_subscription",
        "the command names the capability it disables; the RN capability already is the subscription",
    ),
    "BlengSubscription.cancel": (
        "cancel_operation",
        "one shared cancel for every submission",
    ),
    "BlengSubscription.detach": (
        "detach_subscription",
        "the command names the local observation lane it detaches; the RN capability already is the subscription",
    ),
    "BlengCompanionPresence.detach": (
        "detach_companion_presence",
        "the command names the local observation lane it detaches; the RN capability already is the presence lane",
    ),
    "BlengScan.waitUntilStarted": (
        "wait_scan_started",
        "the scan lane must be installed by the same call",
    ),
    "BlengScan.cancelStart": (
        "cancel_operation",
        "one cancel entry for every submission; the cancel receipt carries the outcome",
    ),
    "BlengSubscription.waitUntilEnabled": (
        "wait_subscription_enabled",
        "the subscription lane must be installed by the same call",
    ),
    "BlengGattCharacteristic.beginRead": (
        "begin_read_characteristic",
        "a characteristic and a descriptor read are different commands",
    ),
    "BlengGattCharacteristic.beginWrite": (
        "begin_write_characteristic",
        "a characteristic and a descriptor write are different commands",
    ),
    "BlengGattDescriptor.beginRead": (
        "begin_read_descriptor",
        "a characteristic and a descriptor read are different commands",
    ),
    "BlengGattDescriptor.beginWrite": (
        "begin_write_descriptor",
        "a characteristic and a descriptor write are different commands",
    ),
    "BlengDeviceQuery.wait": (
        "wait_operation",
        "one shared terminal for plain submissions",
    ),
    "BlengDeviceQuery.cancel": (
        "cancel_operation",
        "one shared cancel for every submission",
    ),
    "BlengPlatformAdopt.wait": (
        "wait_operation",
        "one shared terminal for plain submissions",
    ),
    "BlengPlatformAdopt.cancel": (
        "cancel_operation",
        "one shared cancel for every submission",
    ),
    "BlengDisconnect.wait": (
        "wait_operation",
        "one shared terminal for plain submissions",
    ),
    "BlengDisconnect.cancel": (
        "cancel_operation",
        "one shared cancel for every submission",
    ),
    "BlengPriority.wait": (
        "wait_operation",
        "one shared terminal for plain submissions",
    ),
    "BlengPriority.cancel": (
        "cancel_operation",
        "one shared cancel for every submission",
    ),
    "BlengBond.wait": ("wait_operation", "one shared terminal for plain submissions"),
    "BlengBond.cancel": ("cancel_operation", "one shared cancel for every submission"),
    "BlengGattCacheRefresh.wait": (
        "wait_operation",
        "one shared terminal for plain submissions",
    ),
    "BlengGattCacheRefresh.cancel": (
        "cancel_operation",
        "one shared cancel for every submission",
    ),
    "BlengDescriptorRead.wait": (
        "wait_operation",
        "one shared terminal for plain submissions",
    ),
    "BlengDescriptorRead.cancel": (
        "cancel_operation",
        "one shared cancel for every submission",
    ),
    "BlengDescriptorWrite.wait": (
        "wait_operation",
        "one shared terminal for plain submissions",
    ),
    "BlengDescriptorWrite.cancel": (
        "cancel_operation",
        "one shared cancel for every submission",
    ),
    "BlengGattDiscovery.wait": (
        "wait_operation",
        "one shared terminal for plain submissions",
    ),
    "BlengGattDiscovery.cancel": (
        "cancel_operation",
        "one shared cancel for every submission",
    ),
    "BlengRead.wait": ("wait_operation", "one shared terminal for plain submissions"),
    "BlengRead.cancel": ("cancel_operation", "one shared cancel for every submission"),
    "BlengWrite.wait": ("wait_operation", "one shared terminal for plain submissions"),
    "BlengWrite.cancel": ("cancel_operation", "one shared cancel for every submission"),
    "BlengRssi.wait": ("wait_operation", "one shared terminal for plain submissions"),
    "BlengRssi.cancel": ("cancel_operation", "one shared cancel for every submission"),
    "BlengMtu.wait": ("wait_operation", "one shared terminal for plain submissions"),
    "BlengMtu.cancel": ("cancel_operation", "one shared cancel for every submission"),
    "BlengScanStop.wait": (
        "wait_operation",
        "one shared terminal for plain submissions",
    ),
    "BlengScanStop.cancel": (
        "cancel_operation",
        "one shared cancel for every submission",
    ),
    "BlengSubscriptionDisable.wait": (
        "wait_operation",
        "one shared terminal for plain submissions",
    ),
    "BlengSubscriptionDisable.cancel": (
        "cancel_operation",
        "one shared cancel for every submission",
    ),
}

#: `Interface.method` → why it is model data, not a command.
NO_COMMAND = {
    "BlengConnection.isConnected": "reads the connection capability's own cached state",
    "BlengConnection.localName": "reads the advertisement the capability was adopted with",
    "BlengPeripheral.key": "the native id the capability already carries",
    "BlengPeripheral.localName": "the advertisement the capability was adopted with",
    "BlengScan.isScanning": "the capability's own cached state",
    "BlengAdapterObservation.detach": (
        "a webview ends adapter observation by not pulling it; the adapter stream stays owner-scoped"
    ),
    "BlengGattSession.services": "the discovered topology the GATT session returned",
    "BlengGattService.uuid": "model accessor",
    "BlengGattService.kind": "model accessor",
    "BlengGattService.characteristics": "model accessor",
    "BlengGattCharacteristic.uuid": "model accessor",
    "BlengGattCharacteristic.properties": "model accessor",
    "BlengGattCharacteristic.descriptors": "model accessor",
    "BlengGattDescriptor.uuid": "model accessor",
}

#: Tauri commands with no RN method, and why.
ADAPTER_ONLY = {
    "status": (
        "a webview needs a synchronous snapshot command after a reload; RN's initialize returns it"
    ),
    "check_permissions": (
        "a webview has no PermissionsAndroid equivalent; the plugin asks the OS and answers one word"
    ),
    "request_permissions": (
        "a webview cannot open the OS permission dialog; the plugin raises it and answers the result"
    ),
    "scan_next_batch": (
        "batched IPC pull for webviews; RN drains scan bursts internally inside nextEvent via nextObservations"
    ),
    "subscription_next_batch": (
        "batched IPC pull for webviews; RN drains notification bursts internally inside nextEvent via nextObservations"
    ),
}


def snake_case(name: str) -> str:
    """`beginReadCharacteristic` → `begin_read_characteristic` (the shared word order)."""
    return re.sub(r"(?<!^)(?=[A-Z])", "_", name).lower()


def rn_methods(specs: Path = RN_SPECS) -> dict[str, set[str]]:
    """Every capability method the RN package declares, grouped by interface name."""
    found: dict[str, set[str]] = {}
    for path in sorted(specs.glob("*.ts")):
        # `BlengObject` is the base interface and the bridge install surface is not a capability
        # the Tauri guest mirrors.
        if path.name in {"BlengObject.ts", "NativeBlengBridge.ts"}:
            continue
        text = path.read_text(encoding="utf-8")
        for match in re.finditer(
            r"export\s+interface\s+(\w+)[^{]*\{(.*?)\n\}", text, re.DOTALL
        ):
            name, body = match.group(1), match.group(2)
            methods = set(
                re.findall(r"^\s{2}(\w+)\s*(?:<[^>]*>)?\s*\(", body, re.MULTILINE)
            )
            if methods:
                found[name] = methods
    return found


def tauri_commands(commands_file: Path = TAURI_COMMANDS) -> list[str]:
    """The command list the plugin's ACL is built from, in file order."""
    return [
        line.strip()
        for line in commands_file.read_text(encoding="utf-8").splitlines()
        if line.strip() and not line.lstrip().startswith("#")
    ]


def mapping() -> dict[str, str]:
    """The whole table as `Interface.method` → command (aligned and renamed entries)."""
    return {**ALIGNED, **{key: value[0] for key, value in RENAMED.items()}}


def verify(
    specs: Path = RN_SPECS,
    commands_file: Path = TAURI_COMMANDS,
) -> list[str]:
    """Problems that mean one surface has an operation the other does not name.

    Returns an empty list when the two surfaces are aligned. Each problem is a full sentence, so a
    failing test names the file and the operation instead of only a diff.
    """
    methods = rn_methods(specs)
    commands = tauri_commands(commands_file)
    declared = mapping()
    problems: list[str] = []

    for interface, names in sorted(methods.items()):
        for name in sorted(names):
            key = f"{interface}.{name}"
            if key in NO_COMMAND:
                continue
            if key not in declared:
                problems.append(
                    f"{key}: RN declares this method but the parity table does not name it "
                    f"(add it to ALIGNED/RENAMED, or to NO_COMMAND with a reason)"
                )

    for key in sorted(set(declared) | set(NO_COMMAND)):
        interface, _, name = key.partition(".")
        if name not in methods.get(interface, set()):
            problems.append(
                f"{key}: the parity table names a method the RN specs no longer declare "
                f"(remove the row with the method)"
            )

    for key, command in sorted(declared.items()):
        if command not in commands:
            problems.append(
                f"{key}: maps to `{command}`, which is not in {commands_file.name}"
            )

    for key, command in sorted(ALIGNED.items()):
        expected = snake_case(key.partition(".")[2])
        if expected != command:
            problems.append(
                f"{key}: aligned entries must have the same snake_case name "
                f"(`{expected}`), but it maps to `{command}` — move it to RENAMED with a reason"
            )

    used = set(declared.values())
    for command in commands:
        if command not in used and command not in ADAPTER_ONLY:
            problems.append(
                f"`{command}`: the plugin exposes this command but no RN method maps to it "
                f"(add a parity row, or list it in ADAPTER_ONLY with a reason)"
            )

    for command in sorted(set(ADAPTER_ONLY) - set(commands)):
        problems.append(
            f"ADAPTER_ONLY names `{command}`, which the plugin no longer exposes (remove the row)"
        )

    return problems


#: RN single-operation capability interfaces unified under generic `BlengOperation<T>` in Dart.
FLUTTER_GENERIC_OPERATIONS = frozenset(
    {
        "BlengConnect",
        "BlengDisconnect",
        "BlengDeviceQuery",
        "BlengPlatformAdopt",
        "BlengGattDiscovery",
        "BlengRead",
        "BlengWrite",
        "BlengDescriptorRead",
        "BlengDescriptorWrite",
        "BlengRssi",
        "BlengMtu",
        "BlengPriority",
        "BlengGattCacheRefresh",
        "BlengScanStop",
        "BlengSubscriptionDisable",
    }
)


def flutter_methods(facade_dir: Path = FLUTTER_FACADE) -> dict[str, set[str]]:
    """Every public method and getter declared on Dart facade capability classes."""
    found: dict[str, set[str]] = {}
    extends_map: dict[str, str] = {}
    class_re = re.compile(
        r"^class\s+(Bleng\w+)(?:<[^>]*>)?(?:\s+extends\s+(Bleng\w+)(?:<[^>]*>)?)?[^{]*\{(.*?)\n\}",
        re.MULTILINE | re.DOTALL,
    )
    method_re = re.compile(
        r"^\s{2}(?:[A-Za-z_][\w<>,?.\s]*?)\s+([a-z][A-Za-z0-9_]*)\s*\(",
        re.MULTILINE,
    )
    getter_re = re.compile(
        r"^\s{2}(?:[A-Za-z_][\w<>,?.\s]*?)\s+get\s+([a-z][A-Za-z0-9_]*)\b",
        re.MULTILINE,
    )
    skip = {"if", "for", "while", "switch", "return", "throw"}
    for path in sorted(facade_dir.glob("*.dart")):
        text = path.read_text(encoding="utf-8")
        for match in class_re.finditer(text):
            cls_name, parent_name, body = (
                match.group(1),
                match.group(2),
                match.group(3),
            )
            members = {m for m in method_re.findall(body) if m not in skip}
            members |= set(getter_re.findall(body))
            if members:
                found[cls_name] = members
            if parent_name:
                extends_map[cls_name] = parent_name
    for cls_name, parent_name in extends_map.items():
        if parent_name in found:
            found.setdefault(cls_name, set()).update(found[parent_name])
    return found


#: RN capabilities that map to a top-level Dart entry point rather than a class member.
FLUTTER_TOP_LEVEL = {
    "BlengCentral.initialize": (
        "createBlengCentral",
        "Flutter constructs and starts the central owner in one async factory (`createBlengCentral`)",
    ),
}


def flutter_top_level_functions(facade_dir: Path = FLUTTER_FACADE) -> set[str]:
    """Every public top-level function declared in the Dart facade directory."""
    fn_re = re.compile(
        r"^(?:Future<[^>]*>|[A-Za-z_][\w<>,?.\s]*?)\s+([a-z][A-Za-z0-9_]*)\s*\(",
        re.MULTILINE,
    )
    skip = {"if", "for", "while", "switch", "return", "throw"}
    found: set[str] = set()
    for path in sorted(facade_dir.glob("*.dart")):
        text = path.read_text(encoding="utf-8")
        found.update(m for m in fn_re.findall(text) if m not in skip)
    return found


def verify_flutter(facade_dir: Path = FLUTTER_FACADE) -> list[str]:
    """Ensure every canonical RN/Tauri capability maps to an idiomatic Dart facade member."""
    methods = flutter_methods(facade_dir)
    top_level = flutter_top_level_functions(facade_dir)
    expected_keys = sorted(set(mapping()) | set(NO_COMMAND))
    problems: list[str] = []
    for key in expected_keys:
        if key in FLUTTER_TOP_LEVEL:
            fn_name, _ = FLUTTER_TOP_LEVEL[key]
            if fn_name not in top_level:
                problems.append(
                    f"{key}: Flutter facade is missing top-level `{fn_name}` "
                    f"(expected semantic parity with RN/Tauri capability surface)"
                )
            continue
        cls_name, _, method_name = key.partition(".")
        dart_cls = (
            "BlengOperation" if cls_name in FLUTTER_GENERIC_OPERATIONS else cls_name
        )
        if method_name not in methods.get(dart_cls, set()):
            problems.append(
                f"{key}: Flutter facade is missing `{dart_cls}.{method_name}` "
                f"(expected semantic parity with RN/Tauri capability surface)"
            )
    return problems
