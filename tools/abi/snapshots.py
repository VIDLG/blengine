from __future__ import annotations

import argparse
import difflib
import re
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parents[2]
SNAPSHOT_ROOT = PROJECT_ROOT / "api-snapshots"
GENERATED_ROOT = PROJECT_ROOT / ".work" / "api-snapshot-generated"

BLENG_CORE_RUST_ROOT = PROJECT_ROOT / "crates" / "bleng-core" / "src"
BLENG_CORE_KOTLIN_BINDING = (
    GENERATED_ROOT / "kotlin" / "dev" / "bleng_core" / "ffi" / "bleng_core.kt"
)
BLENG_CORE_SWIFT_BINDING = GENERATED_ROOT / "swift" / "bleng_core.swift"

BLENG_RUST_SOURCES = (
    PROJECT_ROOT / "crates" / "bleng-ffi" / "src" / "central.rs",
    PROJECT_ROOT / "crates" / "bleng-ffi" / "src" / "failure.rs",
    PROJECT_ROOT / "crates" / "bleng-ffi" / "src" / "views" / "adapter.rs",
    PROJECT_ROOT / "crates" / "bleng-ffi" / "src" / "views" / "companion.rs",
    PROJECT_ROOT / "crates" / "bleng-ffi" / "src" / "views" / "connection.rs",
    PROJECT_ROOT / "crates" / "bleng-ffi" / "src" / "views" / "gatt.rs",
    PROJECT_ROOT / "crates" / "bleng-ffi" / "src" / "views" / "link.rs",
    PROJECT_ROOT / "crates" / "bleng-ffi" / "src" / "views" / "notification.rs",
    PROJECT_ROOT / "crates" / "bleng-ffi" / "src" / "views" / "scan.rs",
)
BLENG_KOTLIN_BINDING = (
    GENERATED_ROOT / "kotlin" / "uniffi" / "bleng_ffi" / "bleng_ffi.kt"
)
BLENG_SWIFT_BINDING = GENERATED_ROOT / "swift" / "bleng_ffi.swift"

EXPECTED_GENERATED_FILES = {
    "kotlin/dev/bleng_core/ffi/bleng_core.kt",
    "kotlin/uniffi/bleng_ffi/bleng_ffi.kt",
    "swift/bleng_core.swift",
    "swift/bleng_ffi.swift",
    "swift/bleng_coreFFI.h",
    "swift/bleng_ffiFFI.h",
    "swift/bleng_coreFFI.modulemap",
    "swift/bleng_ffiFFI.modulemap",
}

CANONICAL_BLENG_CORE_IMPORTS = (
    "AdapterSnapshot",
    "CompanionPresence",
    "ConnectionEndReason",
    "DeviceRecord",
    "OperationFailure",
    "ScanOptions",
    "WriteType",
    "CancelOutcome",
)

BLENG_CORE_SNAPSHOT_PATHS = {
    language: SNAPSHOT_ROOT / f"bleng-core-{language}.txt"
    for language in ("rust", "kotlin", "swift")
}
BLENG_SNAPSHOT_PATHS = {
    language: SNAPSHOT_ROOT / f"bleng-{language}.txt"
    for language in ("rust", "kotlin", "swift")
}

BLENG_CORE_DTOS = {
    "AdapterSnapshot",
    "AdapterState",
    "AndroidScanMode",
    "AndroidScanOptions",
    "AndroidScanPhy",
    "AuthorizationState",
    "BlePhy",
    "BluetoothUuid",
    "BondState",
    "CancelOutcome",
    "CharacteristicProperties",
    "CodedPhyOption",
    "CompanionPresence",
    "ConnectionEndReason",
    "ConnectionPriority",
    "DeviceQueryKind",
    "DeviceRecord",
    "FailureDomain",
    "ManufacturerData",
    "ManufacturerDataFilter",
    "MtuInfo",
    "NotificationEndReason",
    "NotificationMode",
    "NotificationModeRequest",
    "OperationFailure",
    "PhyInfo",
    "PhyMask",
    "PhyPreference",
    "Platform",
    "PlatformErrorDetails",
    "ScanOptions",
    "ServiceData",
    "WriteType",
}

BLENG_CORE_DECLARATIONS = {
    language: set(BLENG_CORE_DTOS) for language in ("rust", "kotlin", "swift")
}

BLENG_OBJECTS = {
    "Central",
    "CentralAdapterObservation",
    "CentralBond",
    "CentralCompanionPresenceObservation",
    "CentralConnect",
    "CentralConnection",
    "CentralConnectionPriority",
    "CentralDescriptorRead",
    "CentralDescriptorWrite",
    "CentralDeviceQuery",
    "CentralDisconnect",
    "CentralGattDiscovery",
    "CentralGattSession",
    "CentralMtu",
    "CentralNotificationDisable",
    "CentralNotifications",
    "CentralPeripheral",
    "CentralPhy",
    "CentralPlatformAdoption",
    "CentralRead",
    "CentralRefreshGattCache",
    "CentralRssi",
    "CentralScan",
    "CentralScanStop",
    "CentralWrite",
}

BLENG_RECORDS_AND_ENUMS = {
    "ForeignAdapterObservation",
    "ForeignBondProgress",
    "ForeignCompanionPresenceObservation",
    "ForeignConnectionEnd",
    "ForeignGattCharacteristic",
    "ForeignGattDescriptor",
    "ForeignGattService",
    "ForeignNotificationBatch",
    "ForeignNotificationDeliverySnapshot",
    "ForeignNotificationEndReason",
    "ForeignNotificationObservation",
    "ForeignOwnerClose",
    "ForeignOwnerStart",
    "ForeignResourceCount",
    "ForeignScanAdvertisement",
    "ForeignScanBatch",
    "ForeignScanDeliverySnapshot",
    "ForeignScanEnd",
    "ForeignScanEndReason",
    "ForeignScanObservation",
    "ForeignStreamEndReason",
}

BLENG_DECLARATIONS = {
    "rust": BLENG_OBJECTS
    | BLENG_RECORDS_AND_ENUMS
    | {"BlengFfiError", "CentralFfiError"},
    "kotlin": (
        BLENG_OBJECTS
        | {f"{name}Interface" for name in BLENG_OBJECTS}
        | BLENG_RECORDS_AND_ENUMS
        | {"BlengFfiException", "CentralFfiException"}
    ),
    "swift": (
        BLENG_OBJECTS
        | {f"{name}Protocol" for name in BLENG_OBJECTS}
        | BLENG_RECORDS_AND_ENUMS
        | {"BlengFfiError", "CentralFfiError"}
    ),
}


def _collapse(value: str) -> str:
    value = re.sub(r"\s+", " ", value.strip())
    value = re.sub(r"\s+([,;:)\]>}])", r"\1", value)
    value = re.sub(r"([(\[<{])\s+", r"\1", value)
    return value


def _find_matching(source: str, opening: int, opener: str, closer: str) -> int:
    depth = 0
    index = opening
    quote: str | None = None
    escaped = False
    line_comment = False
    block_comment_depth = 0

    while index < len(source):
        character = source[index]
        following = source[index + 1] if index + 1 < len(source) else ""

        if line_comment:
            if character == "\n":
                line_comment = False
            index += 1
            continue
        if block_comment_depth:
            if character == "/" and following == "*":
                block_comment_depth += 1
                index += 2
                continue
            if character == "*" and following == "/":
                block_comment_depth -= 1
                index += 2
                continue
            index += 1
            continue
        if quote is not None:
            if escaped:
                escaped = False
            elif character == "\\":
                escaped = True
            elif character == quote:
                quote = None
            index += 1
            continue
        if character == "/" and following == "/":
            line_comment = True
            index += 2
            continue
        if character == "/" and following == "*":
            block_comment_depth = 1
            index += 2
            continue
        if character == '"':
            quote = character
            index += 1
            continue
        if character == opener:
            depth += 1
        elif character == closer:
            depth -= 1
            if depth == 0:
                return index
        index += 1

    raise RuntimeError(f"unbalanced {opener}{closer} block at offset {opening}")


def _split_top_level(value: str, delimiter: str = ",") -> list[str]:
    parts: list[str] = []
    start = 0
    depths = {"(": 0, "[": 0, "{": 0, "<": 0}
    closers = {
        ")": "(",
        "]": "[",
        "}": "{",
        ">": "<",
    }
    quote: str | None = None
    escaped = False

    for index, character in enumerate(value):
        if quote is not None:
            if escaped:
                escaped = False
            elif character == "\\":
                escaped = True
            elif character == quote:
                quote = None
            continue
        if character == '"':
            quote = character
            continue
        if character in depths:
            depths[character] += 1
            continue
        if character in closers:
            opener = closers[character]
            depths[opener] = max(0, depths[opener] - 1)
            continue
        if character == delimiter and not any(depths.values()):
            parts.append(value[start:index])
            start = index + 1
    parts.append(value[start:])
    return parts


def _without_rust_noise(value: str) -> str:
    """Strip Rust line comments and single- or multi-line `#[...]` attributes."""
    without_comments = "\n".join(
        line for line in value.splitlines() if not line.strip().startswith("//")
    )
    out: list[str] = []
    index = 0
    length = len(without_comments)
    while index < length:
        if without_comments.startswith("#[", index):
            closing = _find_matching(without_comments, index + 1, "[", "]")
            index = closing + 1
            continue
        out.append(without_comments[index])
        index += 1
    return "".join(out)


def _without_rust_test_modules(source: str) -> str:
    pattern = re.compile(
        r"(?m)^[ \t]*#\[cfg\(test\)\]\s*"
        r"(?:#\[[^\n]*\]\s*)*"
        r"(?:pub(?:\([^)]*\))?\s+)?mod\s+[A-Za-z_][A-Za-z0-9_]*\s*"
        r"(?P<terminator>[;{])"
    )
    parts = []
    previous = 0
    for match in pattern.finditer(source):
        if match.start() < previous:
            continue
        parts.append(source[previous : match.start()])
        if match.group("terminator") == "{":
            previous = _find_matching(source, match.end() - 1, "{", "}") + 1
        else:
            previous = match.end()
    parts.append(source[previous:])
    return "".join(parts)


def _rust_exported_methods(source: str, type_name: str) -> list[str]:
    methods: list[str] = []
    pattern = re.compile(
        rf"(?m)^[ \t]*#\[uniffi::export[^\n]*\]\s*\n[ \t]*impl\s+{re.escape(type_name)}\s*\{{"
    )
    for implementation in pattern.finditer(source):
        opening = source.find("{", implementation.start())
        closing = _find_matching(source, opening, "{", "}")
        body = source[opening + 1 : closing]
        body_offset = opening + 1
        depth = 0
        index = 0
        while index < len(body):
            if body[index] == "{":
                depth += 1
                index += 1
                continue
            if body[index] == "}":
                depth -= 1
                index += 1
                continue
            method = re.match(r"pub\s+(?:async\s+)?(?:const\s+)?fn\s+", body[index:])
            if method and depth == 0:
                signature_start = index
                signature_opening = source.find("{", body_offset + index)
                if signature_opening < 0 or signature_opening > closing:
                    raise RuntimeError(
                        f"cannot find body for {type_name} public method"
                    )
                methods.append(
                    _collapse(source[body_offset + signature_start : signature_opening])
                )
                method_closing = _find_matching(source, signature_opening, "{", "}")
                index = method_closing - body_offset + 1
                continue
            index += 1
    return methods


def _rust_snapshot(*, bleng: bool = False) -> tuple[str, set[str]]:
    definitions: dict[str, str] = {}
    source_by_file: dict[Path, str] = {}
    paths = (
        list(BLENG_RUST_SOURCES)
        if bleng
        else sorted(BLENG_CORE_RUST_ROOT.rglob("*.rs"))
    )

    declaration_pattern = re.compile(
        r"(?m)^(?P<attributes>(?:[ \t]*#\[[^\n]*\]\n|[ \t]*///[^\n]*\n)*)"
        r"[ \t]*(?P<declaration>pub\s+(?P<kind>struct|enum)\s+"
        r"(?P<name>[A-Za-z_][A-Za-z0-9_]*))"
    )
    for path in paths:
        source = _without_rust_test_modules(path.read_text(encoding="utf-8"))
        source_by_file[path] = source

        for match in declaration_pattern.finditer(source):
            if not re.search(
                r"\buniffi::(?:Record|Enum|Error|Object)\b",
                match.group("attributes"),
            ):
                continue
            kind = match.group("kind")
            name = match.group("name")
            declaration_start = match.start("declaration")

            semicolon = source.find(";", declaration_start)
            opening = source.find("{", declaration_start)
            if semicolon >= 0 and (opening < 0 or semicolon < opening):
                definitions[name] = _collapse(source[declaration_start : semicolon + 1])
                continue
            if opening < 0:
                raise RuntimeError(f"cannot find body for Rust {kind} {name}")
            closing = _find_matching(source, opening, "{", "}")
            header = _collapse(source[declaration_start:opening])
            body = _without_rust_noise(source[opening + 1 : closing])

            if kind == "struct":
                fields = [
                    _collapse(field)
                    for field in _split_top_level(body)
                    if field.strip().startswith("pub ")
                ]
                if fields:
                    rendered = "\n".join(
                        [f"{header} {{", *(f"    {field}," for field in fields), "}"]
                    )
                else:
                    rendered = f"{header};"
            else:
                variants = [
                    _collapse(variant)
                    for variant in _split_top_level(body)
                    if variant.strip()
                ]
                rendered = "\n".join(
                    [f"{header} {{", *(f"    {variant}," for variant in variants), "}"]
                )
            definitions[name] = rendered

    if bleng:
        for name in list(definitions):
            if name not in BLENG_OBJECTS:
                continue
            methods: list[str] = []
            for source in source_by_file.values():
                methods.extend(_rust_exported_methods(source, name))
            if methods:
                definitions[name] += "\n\n" + "\n".join(
                    [f"impl {name} {{", *(f"    {method};" for method in methods), "}"]
                )

    if not definitions:
        raise RuntimeError("Rust API extraction produced no declarations")
    rendered = "\n\n".join(definitions[name] for name in sorted(definitions))
    header = (
        "# Reviewed BLeng UniFFI Rust API shape; ABI remains unfrozen."
        if bleng
        else "# Reviewed BLeng Core Rust DTO API shape. Generated by `just binding snapshot-update`."
    )
    return f"{header}\n\n{rendered}\n", set(definitions)


def _kotlin_type(value: str) -> str:
    value = value.replace("`", "")
    value = value.replace("dev.bleng_core.ffi.", "")
    value = value.replace("kotlin.", "")
    return _collapse(value)


def _kotlin_snapshot(*, bleng: bool = False) -> tuple[str, set[str]]:
    binding = BLENG_KOTLIN_BINDING if bleng else BLENG_CORE_KOTLIN_BINDING
    source = binding.read_text(encoding="utf-8")
    allowed = (
        BLENG_DECLARATIONS["kotlin"] if bleng else BLENG_CORE_DECLARATIONS["kotlin"]
    )
    definitions: dict[str, str] = {}
    pattern = re.compile(
        r"(?m)^(?P<kind>public interface|open class|data class|enum class|sealed class)\s+"
        r"(?P<name>[A-Za-z_][A-Za-z0-9_]*)"
    )

    for match in pattern.finditer(source):
        kind = match.group("kind")
        name = match.group("name")
        if name in {"RustBuffer", "FfiConverter", "FfiConverterRustBuffer"}:
            continue
        if name not in allowed:
            component = "bleng" if bleng else "bleng-core"
            raise RuntimeError(
                f"{component} kotlin API snapshot declarations: missing=[], unexpected={[name]}"
            )
        if kind == "open class":
            if bleng and name in BLENG_OBJECTS:
                definitions[name] = f"class {name} : {name}Interface"
            continue
        opening = source.find("{", match.end())
        if opening < 0:
            raise RuntimeError(f"cannot find body for Kotlin {kind} {name}")
        closing = _find_matching(source, opening, "{", "}")
        body = source[opening + 1 : closing]

        if kind == "data class":
            parameter_opening = source.find("(", match.end())
            parameter_closing = _find_matching(source, parameter_opening, "(", ")")
            parameters = [
                _kotlin_type(parameter)
                for parameter in _split_top_level(
                    source[parameter_opening + 1 : parameter_closing]
                )
                if parameter.strip()
            ]
            definitions[name] = "\n".join(
                [f"data class {name}(", *(f"    {item}," for item in parameters), ")"]
            )
        elif kind == "public interface":
            methods = [
                _kotlin_type(line)
                for line in body.splitlines()
                if line.strip().startswith(("fun ", "suspend fun "))
            ]
            definitions[name] = "\n".join(
                [f"interface {name} {{", *(f"    {item}" for item in methods), "}"]
            )
        elif kind == "enum class":
            variants = []
            depth = 0
            for line in body.splitlines():
                stripped = line.strip()
                if depth == 0 and re.fullmatch(r"[A-Z][A-Z0-9_]*[,;]?", stripped):
                    variants.append(stripped.rstrip(",;"))
                depth += line.count("{") - line.count("}")
            if not variants:
                raise RuntimeError(
                    f"Kotlin enum class {name} has no extracted variants"
                )
            definitions[name] = "\n".join(
                [f"enum class {name} {{", *(f"    {item}," for item in variants), "}"]
            )
        else:
            variant_entries: list[tuple[int, str]] = []
            class_pattern = re.compile(
                rf"(?:data\s+)?class\s+(?P<variant>[A-Za-z_][A-Za-z0-9_]*)\s*"
                rf"\((?P<parameters>.*?)\)\s*:\s*{re.escape(name)}\(\)",
                re.DOTALL,
            )
            for variant in class_pattern.finditer(body):
                parameters = [
                    _kotlin_type(parameter).removeprefix("val ")
                    for parameter in _split_top_level(variant.group("parameters"))
                    if parameter.strip()
                ]
                rendered = (
                    f"{variant.group('variant')}({', '.join(parameters)})"
                    if parameters
                    else variant.group("variant")
                )
                variant_entries.append((variant.start(), rendered))
            object_pattern = re.compile(
                rf"(?m)^\s*(?:data\s+)?object\s+(?P<variant>[A-Za-z_][A-Za-z0-9_]*)\s*"
                rf":\s*{re.escape(name)}\(\)"
            )
            variant_entries.extend(
                (variant.start(), variant.group("variant"))
                for variant in object_pattern.finditer(body)
            )
            variants = [item for _, item in sorted(variant_entries)]
            if not variants:
                raise RuntimeError(
                    f"Kotlin sealed class {name} has no extracted variants"
                )
            definitions[name] = "\n".join(
                [f"sealed class {name} {{", *(f"    {item}," for item in variants), "}"]
            )

    if not definitions:
        raise RuntimeError("Kotlin API extraction produced no declarations")
    rendered = "\n\n".join(definitions[name] for name in sorted(definitions))
    header = (
        "# Reviewed BLeng UniFFI Kotlin API shape; ABI remains unfrozen."
        if bleng
        else "# Reviewed BLeng Core Kotlin DTO API shape. Generated by `just binding snapshot-update`."
    )
    return f"{header}\n\n{rendered}\n", set(definitions)


def _direct_swift_members(body: str, keyword: str) -> list[str]:
    members: list[str] = []
    depth = 0
    lines = body.splitlines()
    index = 0
    while index < len(lines):
        line = lines[index]
        stripped = line.strip()
        if depth == 0 and stripped.startswith(f"{keyword} "):
            member = stripped
            parentheses = member.count("(") - member.count(")")
            while parentheses > 0 and index + 1 < len(lines):
                index += 1
                continuation = lines[index].strip()
                member += " " + continuation
                parentheses += continuation.count("(") - continuation.count(")")
            members.append(_collapse(member))
        depth += line.count("{") - line.count("}")
        index += 1
    return members


def _swift_snapshot(*, bleng: bool = False) -> tuple[str, set[str]]:
    binding = BLENG_SWIFT_BINDING if bleng else BLENG_CORE_SWIFT_BINDING
    source = binding.read_text(encoding="utf-8")
    # UniFFI 0.32 emits `public` and the error `enum` on separate lines.
    source = re.sub(r"(?m)^public\s*\n\s*enum ", "public enum ", source)
    allowed = BLENG_DECLARATIONS["swift"] if bleng else BLENG_CORE_DECLARATIONS["swift"]
    definitions: dict[str, str] = {}
    pattern = re.compile(
        r"(?m)^(?P<visibility>public|open)\s+"
        r"(?P<kind>protocol|struct|enum|class)\s+"
        r"(?P<name>[A-Za-z_][A-Za-z0-9_]*)"
    )

    for match in pattern.finditer(source):
        kind = match.group("kind")
        name = match.group("name")
        if name.startswith(("FfiConverter", "Uniffi")) or name in {
            "InitializationResult",
            "RustBuffer",
        }:
            continue
        if name not in allowed:
            component = "bleng" if bleng else "bleng-core"
            raise RuntimeError(
                f"{component} swift API snapshot declarations: missing=[], unexpected={[name]}"
            )
        if kind == "class":
            if bleng and name in BLENG_OBJECTS:
                definitions[name] = f"class {name} : {name}Protocol"
            continue
        opening = source.find("{", match.end())
        if opening < 0:
            raise RuntimeError(f"cannot find body for Swift {kind} {name}")
        closing = _find_matching(source, opening, "{", "}")
        body = source[opening + 1 : closing]

        if kind == "struct":
            fields = _direct_swift_members(body, "public var")
            definitions[name] = "\n".join(
                [f"struct {name} {{", *(f"    {item}" for item in fields), "}"]
            )
        elif kind == "protocol":
            methods = _direct_swift_members(body, "func")
            definitions[name] = "\n".join(
                [f"protocol {name} {{", *(f"    {item}" for item in methods), "}"]
            )
        else:
            variants = _direct_swift_members(body, "case")
            definitions[name] = "\n".join(
                [f"enum {name} {{", *(f"    {item}" for item in variants), "}"]
            )

    if not definitions:
        raise RuntimeError("Swift API extraction produced no declarations")
    rendered = "\n\n".join(definitions[name] for name in sorted(definitions))
    header = (
        "# Reviewed BLeng UniFFI Swift API shape; ABI remains unfrozen."
        if bleng
        else "# Reviewed BLeng Core Swift DTO API shape. Generated by `just binding snapshot-update`."
    )
    return f"{header}\n\n{rendered}\n", set(definitions)


def _verify_generated_layout() -> None:
    missing_inputs = [
        path
        for path in (
            BLENG_CORE_KOTLIN_BINDING,
            BLENG_CORE_SWIFT_BINDING,
            BLENG_KOTLIN_BINDING,
            BLENG_SWIFT_BINDING,
        )
        if not path.is_file()
    ]
    if missing_inputs:
        rendered = "\n".join(
            f"- {path.relative_to(PROJECT_ROOT) if path.is_relative_to(PROJECT_ROOT) else path}"
            for path in missing_inputs
        )
        raise RuntimeError(f"generated bindings are missing:\n{rendered}")

    binding_files = {
        path.relative_to(GENERATED_ROOT).as_posix()
        for path in GENERATED_ROOT.rglob("*")
        if path.is_file()
    }
    missing = EXPECTED_GENERATED_FILES - binding_files
    unexpected = binding_files - EXPECTED_GENERATED_FILES
    if missing or unexpected:
        raise RuntimeError(
            "UniFFI generated bindings must contain strictly bleng_core + bleng_ffi: "
            f"missing={sorted(missing)}, unexpected={sorted(unexpected)}"
        )

    kotlin_source = BLENG_KOTLIN_BINDING.read_text(encoding="utf-8")
    if not all(
        f"import dev.bleng_core.ffi.{name}\n" in kotlin_source
        for name in CANONICAL_BLENG_CORE_IMPORTS
    ):
        raise RuntimeError(
            "bleng_ffi Kotlin binding must import canonical bleng_core types"
        )
    for name in BLENG_CORE_DTOS:
        if re.search(
            rf"(?m)^(?:public interface|open class|data class|sealed class|enum class) {name}\b",
            kotlin_source,
        ):
            raise RuntimeError(f"bleng_ffi Kotlin binding duplicates bleng_core {name}")

    swift_source = BLENG_SWIFT_BINDING.read_text(encoding="utf-8")
    for name in BLENG_CORE_DTOS:
        if re.search(
            rf"(?m)^(?:public|open) (?:protocol|class|struct|enum) {name}\b",
            swift_source,
        ):
            raise RuntimeError(f"bleng_ffi Swift binding duplicates bleng_core {name}")


def _generate_component(*, bleng: bool) -> dict[str, str]:
    extractors = {
        "rust": _rust_snapshot,
        "kotlin": _kotlin_snapshot,
        "swift": _swift_snapshot,
    }
    expected = BLENG_DECLARATIONS if bleng else BLENG_CORE_DECLARATIONS
    label = "bleng" if bleng else "bleng-core"
    snapshots: dict[str, str] = {}
    for language, extractor in extractors.items():
        snapshot, declarations = extractor(bleng=bleng)
        mandatory = expected[language]
        missing = mandatory - declarations
        unexpected = declarations - mandatory
        if missing or unexpected:
            raise RuntimeError(
                f"{label} {language} API snapshot declarations: "
                f"missing={sorted(missing)}, unexpected={sorted(unexpected)}"
            )
        snapshots[language] = snapshot
    return snapshots


def _all_entries() -> list[tuple[Path, str]]:
    _verify_generated_layout()
    bleng_core_snapshots = _generate_component(bleng=False)
    bleng_snapshots = _generate_component(bleng=True)
    return [
        *(
            (BLENG_CORE_SNAPSHOT_PATHS[language], snapshot)
            for language, snapshot in bleng_core_snapshots.items()
        ),
        *(
            (BLENG_SNAPSHOT_PATHS[language], snapshot)
            for language, snapshot in bleng_snapshots.items()
        ),
    ]


def update(*, bleng: bool = False) -> None:
    del bleng
    entries = _all_entries()
    SNAPSHOT_ROOT.mkdir(parents=True, exist_ok=True)
    for path, snapshot in entries:
        path.write_text(snapshot, encoding="utf-8", newline="\n")
    display_root = (
        SNAPSHOT_ROOT.relative_to(PROJECT_ROOT)
        if SNAPSHOT_ROOT.is_relative_to(PROJECT_ROOT)
        else SNAPSHOT_ROOT
    )
    print(f"updated {len(entries)} API snapshots under {display_root}")


def check(*, bleng: bool = False) -> None:
    del bleng
    entries = _all_entries()
    failures: list[str] = []
    for path, actual in entries:
        display_path = (
            path.relative_to(PROJECT_ROOT)
            if path.is_relative_to(PROJECT_ROOT)
            else path
        )
        if not path.is_file():
            failures.append(f"missing snapshot: {display_path}")
            continue
        expected = path.read_text(encoding="utf-8")
        if expected == actual:
            continue
        diff = difflib.unified_diff(
            expected.splitlines(),
            actual.splitlines(),
            fromfile=str(display_path),
            tofile=f"generated-{path.stem}-api",
            lineterm="",
        )
        failures.append("\n".join(diff))

    if failures:
        raise RuntimeError(
            "API snapshots do not match the current reviewed API. "
            "Review the diff, then run `pixi run just binding snapshot-update` "
            "to accept intentional changes.\n\n" + "\n\n".join(failures)
        )
    print(f"verified {len(entries)} reviewed API snapshots")


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Update or verify reviewed Rust/Kotlin/Swift public API snapshots"
    )
    parser.add_argument("action", choices=("update", "check"))
    parser.add_argument(
        "--bleng",
        action="store_true",
        help="compatibility flag; all six two-component snapshots are checked together",
    )
    arguments = parser.parse_args()

    if arguments.action == "update":
        update(bleng=arguments.bleng)
    else:
        check(bleng=arguments.bleng)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
