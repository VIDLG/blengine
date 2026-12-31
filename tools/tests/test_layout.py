"""Protect synthetic/live ownership and acyclic layered `tools/` architecture."""

from __future__ import annotations

import ast
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / "tools"
TESTS = ROOT / "tools/tests"
OBSERVED = TESTS / "observed"
PERIPHERAL = ROOT / "tests/peripherals/nrf52840"
SUPPORT = (TESTS / "support",)
CLI = {
    "tools.rf.cli",
    "tools.react_native.ios_device_build",
}
SHARED_IMPLEMENTATIONS = {
    "host_paths",
    "capture",
    "evidence_io",
    "radio_lease",
}

# Enforce the acyclic `tools/` layering DAG:
#   io -> {scenes, platform, abi, desktop} -> {rf, packaging} -> {react_native, tauri_mobile}
FORBIDDEN_IMPORTS: dict[str, tuple[str, ...]] = {
    "tools/io": (
        "tools.scenes",
        "tools.platform",
        "tools.rf",
        "tools.react_native",
        "tools.tauri_mobile",
        "tools.abi",
        "tools.desktop",
        "tools.packaging",
    ),
    "tools/scenes": (
        "tools.platform",
        "tools.rf",
        "tools.react_native",
        "tools.tauri_mobile",
        "tools.abi",
        "tools.desktop",
        "tools.packaging",
    ),
    "tools/platform": (
        "tools.rf",
        "tools.react_native",
        "tools.tauri_mobile",
        "tools.abi",
        "tools.desktop",
        "tools.packaging",
    ),
    "tools/rf": (
        "tools.react_native",
        "tools.tauri_mobile",
        "tools.abi",
        "tools.desktop",
        "tools.packaging",
    ),
    "tools/abi": (
        "tools.platform",
        "tools.rf",
        "tools.react_native",
        "tools.tauri_mobile",
        "tools.desktop",
        "tools.packaging",
    ),
    "tools/desktop": (
        "tools.platform",
        "tools.rf",
        "tools.react_native",
        "tools.tauri_mobile",
        "tools.abi",
        "tools.packaging",
    ),
    "tools/packaging": (
        "tools.rf",
        "tools.react_native",
        "tools.tauri_mobile",
        "tools.abi",
        "tools.desktop",
    ),
    "tools/react_native": ("tools.tauri_mobile",),
    "tools/tauri_mobile": ("tools.react_native",),
    "tests/peripherals/nrf52840": (
        "tools.rf",
        "tools.desktop",
        "tools.packaging",
        "tools.react_native",
        "tools.tauri_mobile",
        "tools.abi",
    ),
}


def imports(tree: ast.AST, *, path: Path | None = None) -> set[str]:
    """Include from-import members and resolved relative imports."""
    package_parts: tuple[str, ...] = ()
    if path is not None and path.is_relative_to(ROOT):
        rel = path.relative_to(ROOT)
        package_parts = rel.parent.parts
    result: set[str] = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            result.update(alias.name for alias in node.names)
        elif isinstance(node, ast.ImportFrom):
            base: str | None = node.module
            if node.level > 0 and package_parts:
                up = node.level - 1
                prefix = (
                    package_parts[: len(package_parts) - up]
                    if up < len(package_parts)
                    else ()
                )
                if prefix:
                    base = ".".join(
                        (*prefix, *(node.module.split(".") if node.module else ()))
                    )
            if base:
                result.add(base)
                result.update(f"{base}.{alias.name}" for alias in node.names)
    return result


def is_test_module(name: str) -> bool:
    return any(part.startswith("test_") for part in name.split("."))


def is_support(name: str) -> bool:
    return any(
        name == prefix or name.startswith(prefix + ".")
        for prefix in (
            "tools.tests",
            "tests.support",
            "tests.peripherals.nrf52840.support",
            "nrfix.testing",
        )
    )


class ToolingLayoutTests(unittest.TestCase):
    def test_live_modules_cannot_depend_on_synthetic_support_or_test_cases(
        self,
    ) -> None:
        paths = [
            *TOOLS.glob("*.py"),
            *(TOOLS / "io").rglob("*.py"),
            *(TOOLS / "scenes").rglob("*.py"),
            *(TOOLS / "platform").rglob("*.py"),
            *(TOOLS / "rf").rglob("*.py"),
            *(TOOLS / "abi").rglob("*.py"),
            *(TOOLS / "desktop").rglob("*.py"),
            *(TOOLS / "packaging").rglob("*.py"),
            *(TOOLS / "react_native").rglob("*.py"),
            *(TOOLS / "tauri_mobile").rglob("*.py"),
            *PERIPHERAL.rglob("*.py"),
        ]
        for path in paths:
            if path.name.startswith("test_") or "support" in path.parts:
                continue
            with self.subTest(path=path.relative_to(ROOT)):
                dependencies = imports(
                    ast.parse(path.read_text(encoding="utf-8")), path=path
                )
                self.assertFalse(
                    {
                        name
                        for name in dependencies
                        if is_support(name) or is_test_module(name)
                    }
                )
                if path.stem in SHARED_IMPLEMENTATIONS:
                    self.assertFalse(
                        dependencies & CLI, "shared implementation imports its CLI"
                    )

    def test_live_fixture_consumers_leave_device_commands_to_nrfix(self) -> None:
        # Pure-Rust PyO3 wheel exposes read-only schema/profile helpers (and `dk_inventory` in
        # `inventory.py`). Live device commands must go through the pinned `nrfix` CLI subprocess
        # rather than importing private native command or legacy transport handles directly.
        retired_or_cmd_symbols = {
            "BtpSession",
            "CoreCommands",
            "FaultController",
            "GapCommands",
            "GattCommands",
            "VendorCommands",
            "FramedTransport",
            "open_serial",
            "flash",
            "gatt",
            "inspect",
        }
        for directory in (TOOLS / "rf", TOOLS / "desktop", PERIPHERAL):
            for path in directory.glob("*.py"):
                tree = ast.parse(path.read_text(encoding="utf-8"))
                deps = imports(tree, path=path)
                private = {
                    node.attr
                    for node in ast.walk(tree)
                    if isinstance(node, ast.Attribute)
                    and isinstance(node.value, ast.Name)
                    and node.value.id == "fixture"
                    and node.attr
                    in {"_lifecycle", "_peers", "_gap", "_session", "_gatt"}
                }
                forbidden = {
                    dep
                    for dep in deps
                    if dep.startswith("nrfix.")
                    and (
                        dep.rsplit(".", 1)[-1] in retired_or_cmd_symbols
                        or dep.split(".")[1] in {"firmware", "setup", "tooling"}
                        or (
                            dep.split(".")[1] == "_native"
                            and path.name != "inventory.py"
                        )
                    )
                }
                with self.subTest(path=path.relative_to(ROOT)):
                    self.assertFalse(private | forbidden)

    def test_host_tools_do_not_require_a_python_mcp_server(self) -> None:
        for source in TOOLS.rglob("*.py"):
            deps = imports(ast.parse(source.read_text(encoding="utf-8")), path=source)
            self.assertFalse(
                {
                    d
                    for d in deps
                    if d in {"mcp", "tools.agent"}
                    or d.startswith(("mcp.", "tools.agent."))
                },
                source,
            )

    def test_tools_packages_respect_acyclic_layering(self) -> None:
        for rel_dir, forbidden_prefixes in FORBIDDEN_IMPORTS.items():
            base = ROOT / rel_dir
            for path in sorted(base.rglob("*.py")):
                if "__pycache__" in path.parts or path.name.startswith("test_"):
                    continue
                with self.subTest(path=path.relative_to(ROOT)):
                    deps = imports(
                        ast.parse(path.read_text(encoding="utf-8")), path=path
                    )
                    violations = sorted(
                        dep
                        for dep in deps
                        if any(
                            dep == prefix or dep.startswith(prefix + ".")
                            for prefix in forbidden_prefixes
                        )
                    )
                    self.assertEqual(
                        violations,
                        [],
                        f"{path.relative_to(ROOT)} violates acyclic tools layering: {violations}",
                    )

    def test_shared_support_and_tests_do_not_depend_on_other_test_modules(self) -> None:
        paths = [
            *(
                path
                for path in TESTS.rglob("test_*.py")
                if "__pycache__" not in path.parts and "support" not in path.parts
            ),
            *PERIPHERAL.rglob("test_*.py"),
        ]
        helpers = {path for root in SUPPORT for path in root.glob("*.py")}
        for path in [*paths, *sorted(helpers)]:
            with self.subTest(path=path.relative_to(ROOT)):
                tree = ast.parse(path.read_text(encoding="utf-8"))
                dependencies = imports(tree)
                self.assertFalse(
                    {name for name in dependencies if is_test_module(name)}
                )
                if path in helpers:
                    self.assertFalse(
                        any(
                            isinstance(node, ast.Attribute)
                            and node.attr == "TestCase"
                            or isinstance(node, ast.Name)
                            and node.id == "TestCase"
                            for node in ast.walk(tree)
                        ),
                        "support must not instantiate or inherit a test case",
                    )
