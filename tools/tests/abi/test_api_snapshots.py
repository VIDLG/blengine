"""Fail-closed declaration and component accounting for the two-component API snapshots."""

from __future__ import annotations

import re
import tempfile
import unittest
from contextlib import ExitStack
from pathlib import Path
from unittest.mock import patch

from pygments.lexers import RustLexer
from pygments.token import Comment, String

from tools.abi import snapshots as api_snapshots


def _write_tree(root: Path, files: dict[str, str]) -> None:
    for relative, content in files.items():
        path = root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8", newline="\n")


def _minimal_kotlin_bleng() -> str:
    imports = "\n".join(
        f"import dev.bleng_core.ffi.{name}"
        for name in api_snapshots.CANONICAL_BLENG_CORE_IMPORTS
    )
    bodies = [
        f"package uniffi.bleng_ffi\n{imports}\n",
        "sealed class BlengFfiException {\n    class Operation(val failure: OperationFailure) : BlengFfiException()\n}\n",
        "sealed class CentralFfiException {\n    class Closed() : CentralFfiException()\n}\n",
    ]
    for obj in sorted(api_snapshots.BLENG_OBJECTS):
        bodies.append(
            f"public interface {obj}Interface {{\n    fun marker(): Unit\n}}\n"
            f"open class {obj}: {obj}Interface {{\n    override fun marker() {{}}\n}}\n"
        )
    sealed_enums = {
        "ForeignAdapterObservation",
        "ForeignBondProgress",
        "ForeignCompanionPresenceObservation",
        "ForeignNotificationObservation",
        "ForeignScanObservation",
    }
    for rec in sorted(api_snapshots.BLENG_RECORDS_AND_ENUMS):
        if rec.endswith("Reason"):
            bodies.append(f"enum class {rec} {{\n    VALUE,\n}}\n")
        elif rec in sealed_enums:
            bodies.append(
                f"sealed class {rec} {{\n    data object Ended : {rec}()\n}}\n"
            )
        else:
            bodies.append(f"data class {rec} (val ok: Boolean) {{}}\n")
    return "\n".join(bodies)


def _minimal_kotlin_bleng_core() -> str:
    bodies = ["package dev.bleng_core.ffi\n"]
    structs = {
        "AdapterSnapshot",
        "AndroidScanOptions",
        "BluetoothUuid",
        "CharacteristicProperties",
        "CompanionPresence",
        "DeviceRecord",
        "ManufacturerData",
        "ManufacturerDataFilter",
        "MtuInfo",
        "OperationFailure",
        "PlatformErrorDetails",
        "ScanOptions",
        "ServiceData",
    }
    for name in sorted(api_snapshots.BLENG_CORE_DTOS):
        if name in structs:
            bodies.append(f"data class {name} (val raw: String) {{}}\n")
        else:
            bodies.append(f"enum class {name} {{\n    VALUE,\n}}\n")
    return "\n".join(bodies)


def _minimal_swift_bleng_core() -> str:
    bodies: list[str] = []
    structs = {
        "AdapterSnapshot",
        "AndroidScanOptions",
        "BluetoothUuid",
        "CharacteristicProperties",
        "CompanionPresence",
        "DeviceRecord",
        "ManufacturerData",
        "ManufacturerDataFilter",
        "MtuInfo",
        "OperationFailure",
        "PlatformErrorDetails",
        "ScanOptions",
        "ServiceData",
    }
    for name in sorted(api_snapshots.BLENG_CORE_DTOS):
        if name in structs:
            bodies.append(f"public struct {name} {{\n    public var raw: String\n}}\n")
        else:
            bodies.append(f"public enum {name} {{\n    case value\n}}\n")
    return "\n".join(bodies)


def _minimal_swift_bleng() -> str:
    bodies = [
        "public\nenum BlengFfiError {\n    case Operation(failure: OperationFailure)\n}\n",
        "public\nenum CentralFfiError {\n    case Closed\n}\n",
    ]
    for obj in sorted(api_snapshots.BLENG_OBJECTS):
        bodies.append(
            f"public protocol {obj}Protocol: AnyObject {{\n    func marker()\n}}\n"
            f"open class {obj}: {obj}Protocol {{\n}}\n"
        )
    swift_enums = {
        "ForeignAdapterObservation",
        "ForeignBondProgress",
        "ForeignCompanionPresenceObservation",
        "ForeignNotificationObservation",
        "ForeignScanObservation",
    }
    for rec in sorted(api_snapshots.BLENG_RECORDS_AND_ENUMS):
        if rec.endswith("Reason") or rec in swift_enums:
            bodies.append(f"public enum {rec} {{\n    case value\n}}\n")
        else:
            bodies.append(f"public struct {rec} {{\n    public var ok: Bool\n}}\n")
    return "\n".join(bodies)


class ApiSnapshotLayoutTests(unittest.TestCase):
    def setUp(self) -> None:
        self.stack = ExitStack()
        self.addCleanup(self.stack.close)
        self.root = Path(self.stack.enter_context(tempfile.TemporaryDirectory()))
        self.generated = self.root / "generated"
        _write_tree(
            self.generated,
            {
                "kotlin/dev/bleng_core/ffi/bleng_core.kt": _minimal_kotlin_bleng_core(),
                "kotlin/uniffi/bleng_ffi/bleng_ffi.kt": _minimal_kotlin_bleng(),
                "swift/bleng_core.swift": _minimal_swift_bleng_core(),
                "swift/bleng_ffi.swift": _minimal_swift_bleng(),
                "swift/bleng_coreFFI.h": "// header\n",
                "swift/bleng_ffiFFI.h": "// header\n",
                "swift/bleng_coreFFI.modulemap": "module bleng_coreFFI {}\n",
                "swift/bleng_ffiFFI.modulemap": "module bleng_ffiFFI {}\n",
            },
        )
        self.stack.enter_context(
            patch.object(api_snapshots, "GENERATED_ROOT", self.generated)
        )
        self.stack.enter_context(
            patch.object(
                api_snapshots,
                "BLENG_CORE_KOTLIN_BINDING",
                self.generated / "kotlin/dev/bleng_core/ffi/bleng_core.kt",
            )
        )
        self.stack.enter_context(
            patch.object(
                api_snapshots,
                "BLENG_CORE_SWIFT_BINDING",
                self.generated / "swift/bleng_core.swift",
            )
        )
        self.stack.enter_context(
            patch.object(
                api_snapshots,
                "BLENG_KOTLIN_BINDING",
                self.generated / "kotlin/uniffi/bleng_ffi/bleng_ffi.kt",
            )
        )
        self.stack.enter_context(
            patch.object(
                api_snapshots,
                "BLENG_SWIFT_BINDING",
                self.generated / "swift/bleng_ffi.swift",
            )
        )

    def test_verify_generated_layout_accepts_strictly_two_components(self) -> None:
        api_snapshots._verify_generated_layout()

    def test_verify_generated_layout_rejects_unexpected_or_missing_files(self) -> None:
        extra = self.generated / "swift/bleng_supervisor.swift"
        extra.write_text("// stale\n", encoding="utf-8")
        with self.assertRaisesRegex(RuntimeError, "strictly bleng_core \\+ bleng_ffi"):
            api_snapshots._verify_generated_layout()
        extra.unlink()

        header = self.generated / "swift/bleng_ffiFFI.h"
        header.unlink()
        with self.assertRaisesRegex(RuntimeError, "strictly bleng_core \\+ bleng_ffi"):
            api_snapshots._verify_generated_layout()

    def test_verify_generated_layout_rejects_missing_import_and_dto_duplication(
        self,
    ) -> None:
        kt_path = self.generated / "kotlin/uniffi/bleng_ffi/bleng_ffi.kt"
        original_kt = kt_path.read_text(encoding="utf-8")

        kt_path.write_text(
            original_kt.replace("import dev.bleng_core.ffi.AdapterSnapshot\n", ""),
            encoding="utf-8",
        )
        with self.assertRaisesRegex(
            RuntimeError, "must import canonical bleng_core types"
        ):
            api_snapshots._verify_generated_layout()

        kt_path.write_text(
            original_kt + "\ndata class AdapterSnapshot (val dup: Boolean) {}\n",
            encoding="utf-8",
        )
        with self.assertRaisesRegex(
            RuntimeError, "duplicates bleng_core AdapterSnapshot"
        ):
            api_snapshots._verify_generated_layout()
        kt_path.write_text(original_kt, encoding="utf-8")

        swift_path = self.generated / "swift/bleng_ffi.swift"
        original_swift = swift_path.read_text(encoding="utf-8")
        swift_path.write_text(
            original_swift + "\npublic struct PlatformErrorDetails {\n}\n",
            encoding="utf-8",
        )
        with self.assertRaisesRegex(
            RuntimeError, "duplicates bleng_core PlatformErrorDetails"
        ):
            api_snapshots._verify_generated_layout()

    def test_kotlin_and_swift_extractors_enforce_exact_declarations(self) -> None:
        bleng_core_kt, bleng_core_kt_decls = api_snapshots._kotlin_snapshot(bleng=False)
        self.assertEqual(
            bleng_core_kt_decls, api_snapshots.BLENG_CORE_DECLARATIONS["kotlin"]
        )
        self.assertIn("data class AdapterSnapshot(", bleng_core_kt)

        bleng_kt, bleng_kt_decls = api_snapshots._kotlin_snapshot(bleng=True)
        self.assertEqual(bleng_kt_decls, api_snapshots.BLENG_DECLARATIONS["kotlin"])
        self.assertIn("class Central : CentralInterface", bleng_kt)
        self.assertIn("sealed class BlengFfiException {", bleng_kt)
        self.assertIn("sealed class CentralFfiException {", bleng_kt)

        bleng_core_swift, bleng_core_swift_decls = api_snapshots._swift_snapshot(
            bleng=False
        )
        self.assertEqual(
            bleng_core_swift_decls, api_snapshots.BLENG_CORE_DECLARATIONS["swift"]
        )
        self.assertIn("struct PlatformErrorDetails {", bleng_core_swift)

        bleng_swift, bleng_swift_decls = api_snapshots._swift_snapshot(bleng=True)
        self.assertEqual(bleng_swift_decls, api_snapshots.BLENG_DECLARATIONS["swift"])
        self.assertIn("class Central : CentralProtocol", bleng_swift)
        self.assertIn("enum BlengFfiError {", bleng_swift)
        self.assertIn("enum CentralFfiError {", bleng_swift)

        kt_path = self.generated / "kotlin/uniffi/bleng_ffi/bleng_ffi.kt"
        kt_path.write_text(
            kt_path.read_text(encoding="utf-8")
            + "\ndata class Surprise (val x: Int) {}\n",
            encoding="utf-8",
        )
        with self.assertRaisesRegex(RuntimeError, "unexpected=\\['Surprise'\\]"):
            api_snapshots._kotlin_snapshot(bleng=True)

        swift_path = self.generated / "swift/bleng_ffi.swift"
        swift_path.write_text(
            swift_path.read_text(encoding="utf-8")
            + "\npublic struct Surprise {\n    public var x: Int\n}\n",
            encoding="utf-8",
        )
        with self.assertRaisesRegex(RuntimeError, "unexpected=\\['Surprise'\\]"):
            api_snapshots._swift_snapshot(bleng=True)


def _timeout_code(source: str) -> str:
    # Keep attributes (Comment.Preproc) and line breaks for the snapshot helpers.
    code = "".join(
        re.sub(r"[^\n]", " ", text)
        if token in String or token in (Comment.Single, Comment.Multiline)
        else text
        for token, text in RustLexer().get_tokens(source)
    )
    return api_snapshots._without_rust_test_modules(code)


class RustApiExtractionTests(unittest.TestCase):
    def test_bleng_core_rust_snapshot_excludes_non_ffi_types_and_test_modules(
        self,
    ) -> None:
        rendered, declarations = api_snapshots._rust_snapshot(bleng=False)
        self.assertEqual(declarations, api_snapshots.BLENG_CORE_DECLARATIONS["rust"])
        self.assertNotIn("BleBackend", declarations)
        self.assertNotIn("BackendGate", declarations)
        self.assertIn("pub struct AdapterSnapshot {", rendered)

    def test_bleng_rust_snapshot_extracts_central_exported_methods_and_strips_tests(
        self,
    ) -> None:
        rendered, declarations = api_snapshots._rust_snapshot(bleng=True)
        self.assertEqual(declarations, api_snapshots.BLENG_DECLARATIONS["rust"])
        self.assertIn("pub fn native_android()", rendered)
        self.assertIn("pub fn native_apple()", rendered)
        # Non-#[uniffi::export] helper methods (`from_backend`) must never leak into the snapshot.
        self.assertNotIn("from_backend", rendered)
        # Unit-test fixtures under #[cfg(test)] must be ignored.
        self.assertNotIn("mod tests", rendered)

    def test_every_exported_timeout_is_u32_and_validated(self) -> None:
        failure = api_snapshots.PROJECT_ROOT / "crates/bleng-ffi/src/failure.rs"
        checked_methods = self._check_timeouts(
            failure.read_text(encoding="utf-8"),
            [
                path.read_text(encoding="utf-8")
                for path in api_snapshots.BLENG_RUST_SOURCES
            ],
        )
        self.assertGreaterEqual(
            checked_methods,
            15,
            "expected timeout_ms coverage across all exported wait/observation methods",
        )

    def test_timeout_checks_ignore_comments_and_strings(self) -> None:
        helper = "pub(crate) async fn wait_value<T>() { %s\n }"
        method = "#[uniffi::export]\nimpl Lane { pub async fn wait(timeout_ms: u32) { %s\n } }"
        validate = "validate_timeout(timeout_ms)?"
        wait = "wait_value(&self.operation, timeout_ms)"
        for noise in (
            "// %s",
            "/* nested /* comment */ %s */",
            'let _ = "%s";',
            'let _ = r##"quoted " } %s"##;',
        ):
            with self.subTest(noise=noise):
                with self.assertRaisesRegex(AssertionError, "wait_value must gate"):
                    self._check_timeouts(helper % (noise % validate), [])
                with self.assertRaisesRegex(AssertionError, "Lane::wait must validate"):
                    self._check_timeouts(helper % validate, [method % (noise % wait)])

    def _check_timeouts(self, failure_source: str, sources: list[str]) -> int:
        failure_source = _timeout_code(failure_source)
        match = re.search(
            r"pub\(crate\)\s+async\s+fn\s+wait_value\b[^{]*\{", failure_source
        )
        self.assertIsNotNone(match, "missing shared helper wait_value")
        assert match is not None
        closing = api_snapshots._find_matching(
            failure_source, match.end() - 1, "{", "}"
        )
        self.assertRegex(
            failure_source[match.end() : closing],
            r"\bvalidate_timeout\s*\(\s*timeout_ms\s*\)\?",
            "wait_value must gate timeout_ms via validate_timeout",
        )

        checked_methods = 0
        export_impl_pattern = re.compile(
            r"(?m)^[ \t]*#\[uniffi::export[^\n]*\]\s*\n[ \t]*impl\s+"
            r"(?P<type>[A-Za-z_][A-Za-z0-9_]*)\s*\{"
        )
        for raw in sources:
            source = _timeout_code(raw)
            for impl_match in export_impl_pattern.finditer(source):
                type_name = impl_match.group("type")
                impl_open = source.find("{", impl_match.start())
                impl_close = api_snapshots._find_matching(source, impl_open, "{", "}")
                body = source[impl_open + 1 : impl_close]
                body_offset = impl_open + 1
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
                    method_match = re.match(
                        r"pub\s+(?:async\s+)?(?:const\s+)?fn\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)",
                        body[index:],
                    )
                    if method_match and depth == 0:
                        sig_open = source.find("{", body_offset + index)
                        method_close = api_snapshots._find_matching(
                            source, sig_open, "{", "}"
                        )
                        signature = api_snapshots._collapse(
                            source[body_offset + index : sig_open]
                        )
                        method_body = source[sig_open + 1 : method_close]
                        if "timeout_ms" in signature:
                            checked_methods += 1
                            method_label = f"{type_name}::{method_match.group('name')}"
                            self.assertRegex(
                                signature,
                                r"\btimeout_ms:\s*u32\b",
                                f"{method_label} must take timeout_ms: u32",
                            )
                            self.assertRegex(
                                method_body,
                                r"\b(?:validate_timeout\s*\(\s*timeout_ms\s*\)\?|wait_value\s*\([^)]*,\s*timeout_ms\s*\))",
                                f"{method_label} must validate timeout_ms before awaiting",
                            )
                        index = method_close - body_offset + 1
                        continue
                    index += 1
        return checked_methods


class SnapshotRoundTripTests(unittest.TestCase):
    def test_real_generated_bindings_if_present_round_trip(self) -> None:
        # When `just binding generate` has populated `.work/api-snapshot-generated/`, run `update` +
        # `check` into a temporary snapshot root to verify all six files together.
        if not api_snapshots.BLENG_SWIFT_BINDING.is_file():
            self.skipTest("generated bindings not present; run `just binding generate`")
        with tempfile.TemporaryDirectory() as temp:
            snapshot_root = Path(temp)
            with (
                patch.object(api_snapshots, "SNAPSHOT_ROOT", snapshot_root),
                patch.object(
                    api_snapshots,
                    "BLENG_CORE_SNAPSHOT_PATHS",
                    {
                        lang: snapshot_root / f"bleng-core-{lang}.txt"
                        for lang in ("rust", "kotlin", "swift")
                    },
                ),
                patch.object(
                    api_snapshots,
                    "BLENG_SNAPSHOT_PATHS",
                    {
                        lang: snapshot_root / f"bleng-{lang}.txt"
                        for lang in ("rust", "kotlin", "swift")
                    },
                ),
            ):
                api_snapshots.update()
                api_snapshots.check()
                drifted = snapshot_root / "bleng-rust.txt"
                drifted.write_text("stale\n", encoding="utf-8")
                with self.assertRaisesRegex(RuntimeError, "API snapshots do not match"):
                    api_snapshots.check()


if __name__ == "__main__":
    unittest.main()
