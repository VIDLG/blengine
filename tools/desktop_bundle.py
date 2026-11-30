"""Offline invariants of the desktop release bundle.

Building a `.app` needs the Tauri CLI, a Swift toolchain and a signing identity — all of them
machine-local, and installing any of them is a human step. What *can* be checked on every
machine, and what silently breaks a bundle when it drifts, is the configuration itself:

- the bundle is actually enabled (`bundle.active`) and targets an `.app`;
- the identifier, product name and version agree across `tauri.conf.json`, `package.json`
  and the crate;
- the icon the macOS bundler needs exists and is not older than the picture it came from;
- the Bluetooth usage strings and the entitlement are present, so a first launch asks for
  permission instead of being terminated by TCC;
- `frontendDist` exists, so `tauri::generate_context!` embeds the dashboard.

Usage::

    python -m tools.desktop_bundle check
    python -m tools.desktop_bundle check --root examples/tauri-quickstart
"""

from __future__ import annotations

import argparse
import hashlib
import json
import plistlib
from dataclasses import dataclass
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parent.parent
TAURI_ROOT = PROJECT_ROOT / "examples" / "tauri-quickstart"
UI_ROOT = PROJECT_ROOT / "frontends" / "dashboard"

EXPECTED_IDENTIFIER = "dev.blengine.quickstart"
EXPECTED_PRODUCT = "BleHub"
BLUETOOTH_USAGE_KEYS = (
    "NSBluetoothAlwaysUsageDescription",
    "NSBluetoothPeripheralUsageDescription",
)
BLUETOOTH_ENTITLEMENT = "com.apple.security.device.bluetooth"


@dataclass(frozen=True)
class Check:
    name: str
    detail: str
    ok: bool


def _load_json(path: Path) -> dict:
    return json.loads(path.read_text(encoding="utf-8"))


def _load_plist(path: Path) -> dict:
    with path.open("rb") as stream:
        return plistlib.load(stream)


def _version_of_crate(path: Path) -> str | None:
    for line in path.read_text(encoding="utf-8").splitlines():
        stripped = line.strip()
        if stripped.startswith("version"):
            _, _, value = stripped.partition("=")
            candidate = value.strip().strip('"')
            if candidate:
                return candidate
    return None


def inspect(root: Path = TAURI_ROOT, ui_root: Path = UI_ROOT) -> list[Check]:
    """Every invariant, evaluated without network, toolchain or build."""
    checks: list[Check] = []

    def record(name: str, detail: str, ok: bool) -> None:
        checks.append(Check(name=name, detail=detail, ok=ok))

    config_path = root / "tauri.conf.json"
    try:
        config = _load_json(config_path)
    except (OSError, ValueError) as error:
        record("config", f"{config_path}: {error}", False)
        return checks

    bundle = config.get("bundle") or {}
    record(
        "bundle.active",
        f"bundle.active={bundle.get('active')!r}",
        bundle.get("active") is True,
    )
    targets = bundle.get("targets")
    record(
        "bundle.targets",
        f"targets={targets!r}",
        isinstance(targets, list) and "app" in targets,
    )
    record(
        "identifier",
        f"identifier={config.get('identifier')!r}",
        config.get("identifier") == EXPECTED_IDENTIFIER,
    )
    record(
        "productName",
        f"productName={config.get('productName')!r}",
        config.get("productName") == EXPECTED_PRODUCT,
    )

    versions: dict[str, str | None] = {"tauri.conf.json": config.get("version")}
    try:
        versions["package.json"] = _load_json(ui_root / "package.json").get("version")
    except (OSError, ValueError):
        versions["package.json"] = None
    versions["Cargo.toml"] = _version_of_crate(root / "Cargo.toml")
    record(
        "version",
        f"versions={versions}",
        None not in versions.values() and len(set(versions.values())) == 1,
    )

    frontend = (root / (config.get("build") or {}).get("frontendDist", "")).resolve()
    record(
        "frontendDist",
        f"{frontend}",
        frontend.is_dir() and any(frontend.iterdir()),
    )

    icons = bundle.get("icon") or []
    icns = root / "icons" / "icon.icns"
    marker = root / "icons" / "icon.icns.sha256"
    png = root / "icons" / "icon.png"
    record("bundle.icon", f"icon={icons!r}", "icons/icon.icns" in icons)
    record("icon.icns", f"{icns}", icns.is_file() and icns.stat().st_size > 0)
    fresh = (
        png.is_file()
        and marker.is_file()
        and marker.read_text(encoding="ascii").strip()
        == hashlib.sha256(png.read_bytes()).hexdigest()
    )
    record("icon.icns.fresh", f"{marker}", bool(fresh))

    macos = bundle.get("macOS") or {}
    record(
        "macOS.minimumSystemVersion",
        f"minimumSystemVersion={macos.get('minimumSystemVersion')!r}",
        isinstance(macos.get("minimumSystemVersion"), str)
        and macos["minimumSystemVersion"].count(".") == 1,
    )
    entitlements_path = root / (macos.get("entitlements") or "Entitlements.plist")
    try:
        entitlements = _load_plist(entitlements_path)
    except (OSError, plistlib.InvalidFileException) as error:
        record("entitlements", f"{entitlements_path}: {error}", False)
    else:
        record(
            "entitlements",
            f"{entitlements_path}: {sorted(entitlements)}",
            entitlements.get(BLUETOOTH_ENTITLEMENT) is True,
        )

    info_path = root / "Info.plist"
    try:
        info = _load_plist(info_path)
    except (OSError, plistlib.InvalidFileException) as error:
        record("Info.plist", f"{info_path}: {error}", False)
    else:
        missing = [
            key
            for key in BLUETOOTH_USAGE_KEYS
            if not isinstance(info.get(key), str) or not info[key].strip()
        ]
        record("Info.plist", f"missing/empty={missing}", not missing)

    csp = (((config.get("app") or {}).get("security")) or {}).get("csp") or ""
    record(
        "csp",
        "script-src 'self'",
        "script-src 'self'" in csp and "unsafe-inline" not in csp,
    )
    return checks


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    subparsers = parser.add_subparsers(dest="command", required=True)
    check_parser = subparsers.add_parser("check")
    _ = check_parser.add_argument("--root", type=Path, default=TAURI_ROOT)
    _ = check_parser.add_argument("--ui-root", type=Path, default=UI_ROOT)
    arguments = parser.parse_args(argv)

    checks = inspect(arguments.root, arguments.ui_root)
    failed = [check for check in checks if not check.ok]
    for check in checks:
        print(f"{'ok  ' if check.ok else 'FAIL'} {check.name}: {check.detail}")
    if failed:
        print(f"desktop_bundle=failed {len(failed)} of {len(checks)}")
        return 1
    print(f"desktop_bundle=passed {len(checks)} checks")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
