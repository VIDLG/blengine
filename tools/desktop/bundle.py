"""Offline invariants of the desktop release bundle.

Building a `.app` needs the Tauri CLI, a Swift toolchain and a signing identity — all of them
machine-local, and installing any of them is a human step. What *can* be checked on every
machine, and what silently breaks a bundle when it drifts, is the configuration itself:

- the bundle is actually enabled (`bundle.active`) and targets an `.app`;
- the identifier, product name and version agree across `tauri.conf.json`, `package.json`
  and the crate;
- the icon the macOS bundler needs exists and is not older than the picture it came from;
- the Bluetooth usage string and the entitlement are present, so a first launch asks for
  permission instead of being terminated by TCC;
- `frontendDist` exists, so `tauri::generate_context!` embeds the dashboard.

Usage::

    python -m tools.desktop.bundle check              # every registered app
    python -m tools.desktop.bundle check workbench    # one of them
"""

from __future__ import annotations

import argparse
import hashlib
import json
import plistlib
from dataclasses import dataclass
from pathlib import Path

import tomllib

PROJECT_ROOT = Path(__file__).resolve().parents[2]


@dataclass(frozen=True)
class App:
    """One Tauri app whose bundle configuration has declared invariants.

    `identifier` and `product` are the reviewed values. Keeping them as literals here is
    intentional: the gate exists so a rename fails as a deliberate act, and everything that
    builds a path reads `tauri.conf.json` instead.
    """

    name: str
    root: Path
    identifier: str
    product: str


# Every app in the tree that declares a macOS release bundle. A new one is added here, which is
# what puts it under `just tauri::bundle-check`; the tool never guesses expectations from the
# config it is checking.
APPS: dict[str, App] = {
    "quickstart": App(
        name="quickstart",
        root=PROJECT_ROOT / "examples" / "tauri-quickstart",
        identifier="dev.blengine.quickstart",
        product="BLEngine",
    ),
    "workbench": App(
        name="workbench",
        root=PROJECT_ROOT / "tests" / "consumers" / "tauri-bleng",
        identifier="dev.blengine.workbench",
        product="BLEngine Workbench",
    ),
}
# The one key macOS 10.15+ and iOS 13+ consult. `NSBluetoothPeripheralUsageDescription` exists for
# iOS <= 12 only, which is below every deployment target these lanes declare (macOS 13, iOS 15),
# so requiring it would force dead configuration into each Info.plist.
BLUETOOTH_USAGE_KEYS = ("NSBluetoothAlwaysUsageDescription",)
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
    try:
        parsed = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError):
        return None
    package = parsed.get("package")
    if not isinstance(package, dict):
        return None
    version = package.get("version")
    return version if isinstance(version, str) and version else None


def inspect(app: App, ui_root: Path | None = None) -> list[Check]:
    """Every invariant of one app's bundle, evaluated without network, toolchain or build."""
    checks: list[Check] = []
    root = app.root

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
        config.get("identifier") == app.identifier,
    )
    record(
        "productName",
        f"productName={config.get('productName')!r}",
        config.get("productName") == app.product,
    )

    versions: dict[str, str | None] = {"tauri.conf.json": config.get("version")}
    # The version in `package.json` has to be the one of the front end *this* app embeds. It used
    # to be the single shared dashboard; each app now names its own, so it is derived from
    # `frontendDist` instead of from a module-level constant.
    raw_dist = (config.get("build") or {}).get("frontendDist")
    has_frontend_dist = isinstance(raw_dist, str) and bool(raw_dist.strip())
    frontend = (root / raw_dist).resolve() if has_frontend_dist else root.resolve()
    embedded_ui = ui_root if ui_root is not None else frontend.parent
    try:
        versions["package.json"] = _load_json(embedded_ui / "package.json").get(
            "version"
        )
    except (OSError, ValueError):
        versions["package.json"] = None
    versions["Cargo.toml"] = _version_of_crate(root / "Cargo.toml")
    record(
        "version",
        f"versions={versions}",
        None not in versions.values() and len(set(versions.values())) == 1,
    )

    record(
        "frontendDist",
        f"{frontend}" if has_frontend_dist else f"missing ({raw_dist!r})",
        has_frontend_dist
        and frontend != root.resolve()
        and frontend.is_dir()
        and (frontend / "index.html").is_file(),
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
    _ = check_parser.add_argument(
        "apps",
        nargs="*",
        choices=sorted(APPS),
        help="apps to check (default: every registered app)",
    )
    arguments = parser.parse_args(argv)

    names = arguments.apps or sorted(APPS)
    failed: list[str] = []
    total = 0
    for name in names:
        checks = inspect(APPS[name])
        total += len(checks)
        failed.extend(f"{name}.{check.name}" for check in checks if not check.ok)
        print(f"[{name}] {APPS[name].root}")
        for check in checks:
            print(f"{'ok  ' if check.ok else 'FAIL'} {check.name}: {check.detail}")
    if failed:
        print(
            f"desktop_bundle=failed {len(failed)} of {total} checks: "
            + ", ".join(failed)
        )
        return 1
    print(f"desktop_bundle=passed {total} checks ({', '.join(names)})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
