"""Unit tests for the Apple desktop linkage checker."""

from __future__ import annotations

import re
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from tools import desktop_apple_link as link

NM_OK = """
0000000100001234 T _bleng_apple_launch_backend
0000000100002345 T _uniffi_blehub_fn_func_deliver_backend
0000000100003456 T _main
"""

NM_MISSING_LAUNCHER = """
0000000100002345 T _uniffi_blehub_fn_func_deliver_backend
0000000100003456 T _main
"""

OTOOL_OK = """
target/debug/bleng-desktop:
\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1.0.0)
\t/usr/lib/swift/libswiftCore.dylib (compatibility version 1.0.0, current version 1.0.0)
"""

OTOOL_SECOND_COPY = """
target/debug/bleng-desktop:
\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1.0.0)
\t@rpath/libblehub_uniffi.dylib (compatibility version 0.0.0, current version 0.0.0)
"""

OTOOL_RPATH_CONCURRENCY = """
target/debug/bleng-desktop:
\t/usr/lib/swift/libswiftCore.dylib (compatibility version 0.0.0, current version 0.0.0)
\t@rpath/libswift_Concurrency.dylib (compatibility version 0.0.0, current version 0.0.0)
"""

OTOOL_LOAD_RPATH = """
Load command 12
          cmd LC_RPATH
      cmdsize 32
         path /usr/lib/swift (offset 12)
Load command 13
          cmd LC_LOAD_DYLIB
      cmdsize 56
"""

OTOOL_LOAD_NO_RPATH = """
Load command 12
          cmd LC_LOAD_DYLIB
      cmdsize 56
"""


class ParseTests(unittest.TestCase):
    def test_parse_nm_collects_underscore_symbols(self) -> None:
        symbols = link.parse_nm(NM_OK)
        self.assertEqual(
            symbols,
            {
                "_bleng_apple_launch_backend",
                "_uniffi_blehub_fn_func_deliver_backend",
                "_main",
            },
        )

    def test_parse_otool_skips_header_and_non_dylib_lines(self) -> None:
        dependencies = link.parse_otool(OTOOL_OK)
        self.assertEqual(
            dependencies,
            [
                "/usr/lib/libSystem.B.dylib",
                "/usr/lib/swift/libswiftCore.dylib",
            ],
        )


class EvaluateTests(unittest.TestCase):
    def test_parse_otool_load_collects_rpaths(self) -> None:
        self.assertEqual(link.parse_otool_load(OTOOL_LOAD_RPATH), ["/usr/lib/swift"])
        self.assertEqual(link.parse_otool_load(OTOOL_LOAD_NO_RPATH), [])

    def test_a_complete_link_passes(self) -> None:
        report = link.evaluate(link.parse_nm(NM_OK), link.parse_otool(OTOOL_OK))
        self.assertTrue(report.ok)

    def test_a_swift_runtime_rpath_dependency_needs_an_rpath(self) -> None:
        dependencies = link.parse_otool(OTOOL_RPATH_CONCURRENCY)
        without = link.evaluate(link.parse_nm(NM_OK), dependencies)
        self.assertFalse(without.ok)
        self.assertEqual(
            without.unresolvable_rpath_dependencies,
            ("@rpath/libswift_Concurrency.dylib",),
        )

        # `/usr/lib/swift` is the dyld shared cache: the dylib has no file on disk, and
        # dyld still resolves it, so the prefix alone counts.
        with_rpath = link.evaluate(
            link.parse_nm(NM_OK),
            dependencies,
            link.parse_otool_load(OTOOL_LOAD_RPATH),
        )
        self.assertTrue(with_rpath.ok)

    def test_an_rpath_dependency_resolves_from_a_file(self) -> None:
        with TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "Frameworks").mkdir()
            (root / "Frameworks" / "libfoo.dylib").write_text("", encoding="utf-8")
            dependencies = ["@rpath/libfoo.dylib"]
            self.assertTrue(
                link.evaluate(
                    link.parse_nm(NM_OK),
                    dependencies,
                    ["@executable_path/Frameworks"],
                    root,
                ).ok
            )
            # A different rpath does not cover it.
            self.assertFalse(
                link.evaluate(
                    link.parse_nm(NM_OK), dependencies, ["/elsewhere"], root
                ).ok
            )

    def test_a_missing_launcher_symbol_fails(self) -> None:
        report = link.evaluate(
            link.parse_nm(NM_MISSING_LAUNCHER), link.parse_otool(OTOOL_OK)
        )
        self.assertEqual(report.missing_symbols, ("_bleng_apple_launch_backend",))
        self.assertFalse(report.ok)

    def test_a_second_uniffi_runtime_fails(self) -> None:
        report = link.evaluate(
            link.parse_nm(NM_OK), link.parse_otool(OTOOL_SECOND_COPY)
        )
        self.assertEqual(
            report.forbidden_dependencies, ("@rpath/libblehub_uniffi.dylib",)
        )
        self.assertFalse(report.ok)


class VerifyTests(unittest.TestCase):
    def test_verify_runs_nm_then_otool(self) -> None:
        with TemporaryDirectory() as directory:
            binary = Path(directory) / "blehub"
            binary.write_text("", encoding="utf-8")
            calls: list[list[str]] = []

            def run(command: list[str]) -> str:
                calls.append(list(command))
                if command[0] == "nm":
                    return NM_OK
                return OTOOL_OK if "-L" in command else OTOOL_LOAD_RPATH

            report = link.verify(binary, run=run)

        self.assertTrue(report.ok)
        self.assertEqual([call[0] for call in calls], ["nm", "otool", "otool"])
        self.assertEqual(calls[0][-1], str(binary))
        self.assertEqual(calls[2][1], "-l")

    def test_verify_rejects_a_missing_binary(self) -> None:
        with self.assertRaises(FileNotFoundError):
            link.verify(Path("/nonexistent/blehub"))


class AppleManifestAgreementTests(unittest.TestCase):
    """Both Apple manifests must name the same staged UniFFI package.

    `platforms/apple-host` (host assembly) and `platforms/apple` (the backend
    package) each compute the staging path from their own directory, because Xcode evaluates a
    manifest without the caller's environment. If the two literals drift, SwiftPM resolves the
    bindings from two different places — one of them stale — and the binary aborts at run time
    with `UniFFI API checksum mismatch` instead of failing to build.
    """

    ROOT = Path(__file__).resolve().parents[1]
    STAGED = ROOT / ".work/staged/apple-production-bindings"

    def test_both_manifests_resolve_the_same_staged_uniffi_package(self) -> None:
        manifests = {
            "launcher": self.ROOT / "platforms/apple-host/Package.swift",
            "platform": self.ROOT / "platforms/apple/Package.swift",
        }
        resolved = {}
        for name, path in manifests.items():
            source = path.read_text(encoding="utf-8")
            match = re.search(r'let stagedPath = "([^"]+)"', source)
            self.assertIsNotNone(match, f"{name} manifest has no literal stagedPath")
            resolved[name] = (path.parent / match.group(1)).resolve()
        self.assertEqual(resolved["launcher"], resolved["platform"])
        self.assertEqual(resolved["launcher"], self.STAGED.resolve())


if __name__ == "__main__":
    unittest.main()
