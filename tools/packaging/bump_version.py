"""Structurally synchronize BLEngine's version across owned manifests and lockfiles.

Unlike text search-and-replace, this tool parses JSON manifests/lockfiles and scopes TOML/YAML/Pod
lockfile updates strictly to BLEngine-owned package entries, so third-party dependencies that happen
to share the old version string (e.g. `node_modules/yocto-queue@0.1.0`) are never touched.

Usage:
    pixi run python -m tools.packaging.bump_version 0.1.2
    pixi run just package::bump-version 0.1.2
"""

from __future__ import annotations

import argparse
import json
import re
from pathlib import Path

from tools.packaging.changelog import (
    CHANGELOG_EN,
    CHANGELOG_ZH,
    check_changelog_sync,
)

PROJECT_ROOT = Path(__file__).resolve().parents[2]
SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+$")

JSON_MANIFESTS = (
    "crates/bleng-core/ts/package.json",
    "crates/bleng-wire/ts/package.json",
    "integrations/react-native-bleng/package.json",
    "integrations/tauri-plugin-bleng/guest-js/package.json",
    "frontends/dashboard/package.json",
    "examples/react-native-bleng-quickstart/package.json",
    "examples/tauri-quickstart/ui/package.json",
    "examples/tauri-quickstart/tauri.conf.json",
    "tests/consumers/desktop/package.json",
    "tests/consumers/packaged/package.json",
    "tests/consumers/react-native-bleng/package.json",
    "tests/consumers/tauri-bleng/tauri.conf.json",
)

NPM_LOCKFILES = (
    "integrations/react-native-bleng/package-lock.json",
    "tests/consumers/react-native-bleng/package-lock.json",
)

CARGO_MANIFESTS = (
    ("Cargo.toml", "workspace.package"),
    ("integrations/tauri-plugin-bleng/Cargo.toml", "package"),
    ("examples/tauri-quickstart/Cargo.toml", "package"),
    ("tests/consumers/tauri-bleng/Cargo.toml", "package"),
)

CARGO_LOCKFILES = (
    "Cargo.lock",
    "integrations/tauri-plugin-bleng/Cargo.lock",
    "examples/tauri-quickstart/Cargo.lock",
    "tests/consumers/tauri-bleng/Cargo.lock",
)

OWNED_RUST_CRATES = frozenset(
    {
        "bleng",
        "bleng-backend-android",
        "bleng-backend-apple",
        "bleng-backend-in-memory",
        "bleng-backend-kit",
        "bleng-core",
        "bleng-desktop-cli",
        "bleng-ffi",
        "bleng-server",
        "bleng-tauri",
        "bleng-tauri-quickstart",
        "bleng-testkit",
        "bleng-wire",
        "tauri-plugin-bleng",
    }
)

PUBSPEC_MANIFESTS = (
    "integrations/flutter-bleng/pubspec.yaml",
    "examples/flutter-bleng-quickstart/pubspec.yaml",
    "tests/consumers/flutter-bleng/pubspec.yaml",
)

PUBSPEC_LOCKFILES = (
    "examples/flutter-bleng-quickstart/pubspec.lock",
    "tests/consumers/flutter-bleng/pubspec.lock",
)

ANCHORED_PATTERNS: tuple[tuple[str, re.Pattern[str], str], ...] = (
    (
        "tests/consumers/packaged/pnpm-workspace.yaml",
        re.compile(r"(@blengine/bleng-core@)\d+\.\d+\.\d+"),
        r"\g<1>{version}",
    ),
    (
        "tests/consumers/packaged/pnpm-workspace.yaml",
        re.compile(
            r"(dist/@blengine/bleng-core/)\d+\.\d+\.\d+(/blengine-bleng-core-)\d+\.\d+\.\d+(\.tgz)"
        ),
        r"\g<1>{version}\g<2>{version}\g<3>",
    ),
    (
        "integrations/react-native-bleng/README.md",
        re.compile(r"(dev\.blengine:bleng:)\d+\.\d+\.\d+"),
        r"\g<1>{version}",
    ),
    (
        "integrations/react-native-bleng/README.zh-CN.md",
        re.compile(r"(dev\.blengine:bleng:)\d+\.\d+\.\d+"),
        r"\g<1>{version}",
    ),
    (
        "integrations/flutter-bleng/README.md",
        re.compile(r"(dev\.blengine:bleng:)\d+\.\d+\.\d+"),
        r"\g<1>{version}",
    ),
    (
        "integrations/flutter-bleng/README.zh-CN.md",
        re.compile(r"(dev\.blengine:bleng:)\d+\.\d+\.\d+"),
        r"\g<1>{version}",
    ),
    (
        "integrations/tauri-plugin-bleng/README.md",
        re.compile(r"(dist/@blengine/tauri-bleng/)\d+\.\d+\.\d+(/)"),
        r"\g<1>{version}\g<2>",
    ),
    (
        "tests/consumers/packaged/README.md",
        re.compile(r"(@blengine/bleng-core@)\d+\.\d+\.\d+"),
        r"\g<1>{version}",
    ),
)

DIST_TARBALL_SPEC = re.compile(
    r"^(file:[^\s\"]*dist/@blengine/[^/]+/)\d+\.\d+\.\d+(/blengine-[^/]+-)\d+\.\d+\.\d+(\.tgz)$"
)


def _update_json_manifest(path: Path, target: str, *, write: bool = True) -> bool:
    original = path.read_text(encoding="utf-8")
    data = json.loads(original)
    mutated = False
    if "version" in data and data["version"] != target:
        data["version"] = target
        mutated = True
    for section in ("dependencies", "devDependencies", "peerDependencies"):
        deps = data.get(section)
        if not isinstance(deps, dict):
            continue
        for name, spec in list(deps.items()):
            if not name.startswith("@blengine/") or not isinstance(spec, str):
                continue
            if SEMVER_RE.match(spec):
                if spec != target:
                    deps[name] = target
                    mutated = True
            else:
                match = DIST_TARBALL_SPEC.match(spec)
                if match:
                    updated = f"{match.group(1)}{target}{match.group(2)}{target}{match.group(3)}"
                    if spec != updated:
                        deps[name] = updated
                        mutated = True
    if mutated:
        if write:
            path.write_text(
                json.dumps(data, indent=2, ensure_ascii=False) + "\n",
                encoding="utf-8",
            )
        return True
    return False


def _update_npm_lockfile(path: Path, target: str, *, write: bool = True) -> bool:
    original = path.read_text(encoding="utf-8")
    data = json.loads(original)
    mutated = False
    if data.get("version") != target:
        data["version"] = target
        mutated = True
    packages = data.get("packages")
    if isinstance(packages, dict):
        if (
            "" in packages
            and isinstance(packages[""], dict)
            and packages[""].get("version") != target
        ):
            packages[""]["version"] = target
            mutated = True
        for key, meta in packages.items():
            if key.startswith("node_modules/") or not isinstance(meta, dict):
                continue
            if (
                str(meta.get("name", "")).startswith("@blengine/")
                and meta.get("version") != target
            ):
                meta["version"] = target
                mutated = True
    if mutated:
        if write:
            path.write_text(
                json.dumps(data, indent=2, ensure_ascii=False) + "\n",
                encoding="utf-8",
            )
        return True
    return False


def _update_cargo_manifest(
    path: Path, section_header: str, target: str, *, write: bool = True
) -> bool:
    original = path.read_text(encoding="utf-8")
    lines = original.splitlines(keepends=True)
    in_section = False
    replaced = False
    header_token = f"[{section_header}]"
    for idx, line in enumerate(lines):
        stripped = line.strip()
        if stripped.startswith("[") and stripped.endswith("]"):
            in_section = stripped == header_token
            continue
        if in_section and re.match(r'^version\s*=\s*"\d+\.\d+\.\d+"', stripped):
            lines[idx] = re.sub(r'"\d+\.\d+\.\d+"', f'"{target}"', line, count=1)
            replaced = True
            break
    if not replaced:
        raise ValueError(f"did not find version under [{section_header}] in {path}")
    rendered = "".join(lines)
    if rendered != original:
        if write:
            path.write_text(rendered, encoding="utf-8")
        return True
    return False


def _update_cargo_lockfile(path: Path, target: str, *, write: bool = True) -> bool:
    original = path.read_text(encoding="utf-8")
    lines = original.splitlines(keepends=True)
    current_name: str | None = None
    for idx, line in enumerate(lines):
        stripped = line.strip()
        if stripped == "[[package]]":
            current_name = None
            continue
        name_match = re.match(r'^name\s*=\s*"([^"]+)"$', stripped)
        if name_match:
            current_name = name_match.group(1)
            continue
        if current_name in OWNED_RUST_CRATES and re.match(
            r'^version\s*=\s*"\d+\.\d+\.\d+"$', stripped
        ):
            lines[idx] = f'version = "{target}"\n'
            current_name = None
    rendered = "".join(lines)
    if rendered != original:
        if write:
            path.write_text(rendered, encoding="utf-8")
        return True
    return False


def _update_pubspec_manifest(path: Path, target: str, *, write: bool = True) -> bool:
    original = path.read_text(encoding="utf-8")
    rendered, count = re.subn(
        r"^(version:\s*)\d+\.\d+\.\d+(\b.*)$",
        rf"\g<1>{target}\g<2>",
        original,
        count=1,
        flags=re.MULTILINE,
    )
    if count != 1:
        raise ValueError(f"missing top-level version field in {path}")
    if rendered != original:
        if write:
            path.write_text(rendered, encoding="utf-8")
        return True
    return False


def _update_pubspec_lockfile(path: Path, target: str, *, write: bool = True) -> bool:
    original = path.read_text(encoding="utf-8")
    lines = original.splitlines(keepends=True)
    in_flutter_bleng = False
    for idx, line in enumerate(lines):
        if re.match(r"^  [a-zA-Z0-9_]+:\s*$", line):
            in_flutter_bleng = line.strip() == "flutter_bleng:"
            continue
        if in_flutter_bleng and re.match(r'^    version:\s*"\d+\.\d+\.\d+"\s*$', line):
            lines[idx] = f'    version: "{target}"\n'
            in_flutter_bleng = False
    rendered = "".join(lines)
    if rendered != original:
        if write:
            path.write_text(rendered, encoding="utf-8")
        return True
    return False


def bump_version(
    target: str, *, root: Path = PROJECT_ROOT, check_only: bool = False
) -> list[str]:
    if not SEMVER_RE.match(target):
        raise ValueError(f"version must be strict X.Y.Z semver, got {target!r}")

    write = not check_only
    changed: list[str] = []

    version_file = root / "VERSION"
    if version_file.exists():
        new_text = f"{target}\n"
        if version_file.read_text(encoding="utf-8") != new_text:
            if write:
                version_file.write_text(new_text, encoding="utf-8")
            changed.append("VERSION")

    for rel in JSON_MANIFESTS:
        path = root / rel
        if path.exists() and _update_json_manifest(path, target, write=write):
            changed.append(rel)

    for rel in NPM_LOCKFILES:
        path = root / rel
        if path.exists() and _update_npm_lockfile(path, target, write=write):
            changed.append(rel)

    for rel, section in CARGO_MANIFESTS:
        path = root / rel
        if path.exists() and _update_cargo_manifest(path, section, target, write=write):
            changed.append(rel)

    for rel in CARGO_LOCKFILES:
        path = root / rel
        if path.exists() and _update_cargo_lockfile(path, target, write=write):
            changed.append(rel)

    for rel in PUBSPEC_MANIFESTS:
        path = root / rel
        if path.exists() and _update_pubspec_manifest(path, target, write=write):
            changed.append(rel)

    for rel in PUBSPEC_LOCKFILES:
        path = root / rel
        if path.exists() and _update_pubspec_lockfile(path, target, write=write):
            changed.append(rel)

    for rel, pattern, template in ANCHORED_PATTERNS:
        path = root / rel
        if not path.exists():
            continue
        original = path.read_text(encoding="utf-8")
        rendered, count = pattern.subn(template.format(version=target), original)
        if count == 0:
            raise ValueError(f"expected version pattern {pattern.pattern!r} in {rel}")
        if rendered != original:
            if write:
                path.write_text(rendered, encoding="utf-8")
            if rel not in changed:
                changed.append(rel)

    return changed


def check_version_sync(*, root: Path = PROJECT_ROOT) -> list[str]:
    """Return all owned files that disagree with `root / VERSION` without modifying disk."""
    current = (root / "VERSION").read_text(encoding="utf-8").strip()
    drifted = bump_version(current, root=root, check_only=True)
    if (root / CHANGELOG_EN).is_file() or (root / CHANGELOG_ZH).is_file():
        drifted.extend(check_changelog_sync(current, root=root))
    return drifted


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "version",
        nargs="?",
        help="Target X.Y.Z semantic version (omit when using --check)",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="Verify every owned manifest and lockfile already matches VERSION without writing",
    )
    parser.add_argument(
        "--root",
        type=Path,
        default=PROJECT_ROOT,
        help="Repository root directory",
    )
    args = parser.parse_args()
    resolved_root = args.root.resolve()
    if args.check:
        target = (
            args.version
            or (resolved_root / "VERSION").read_text(encoding="utf-8").strip()
        )
        drifted = bump_version(target, root=resolved_root, check_only=True)
        if (resolved_root / CHANGELOG_EN).is_file() or (
            resolved_root / CHANGELOG_ZH
        ).is_file():
            drifted.extend(check_changelog_sync(target, root=resolved_root))
        if drifted:
            print(f"version_drift={len(drifted)} expected={target}")
            for rel in drifted:
                print(f"  {rel}")
            return 1
        print(f"version_sync=ok version={target}")
        return 0
    if not args.version:
        parser.error("version is required unless --check is passed")
    changed = bump_version(args.version, root=resolved_root)
    print(f"version={args.version} updated_files={len(changed)}")
    for rel in changed:
        print(f"  {rel}")
    if (resolved_root / CHANGELOG_EN).is_file() or (
        resolved_root / CHANGELOG_ZH
    ).is_file():
        changelog_issues = check_changelog_sync(args.version, root=resolved_root)
        if changelog_issues:
            print(
                f"changelog_pending={len(changelog_issues)} "
                f"(add ## [{args.version}] to {CHANGELOG_EN} and {CHANGELOG_ZH}; "
                f"run `pixi run just package::changelog-draft {args.version}`)"
            )
            for issue in changelog_issues:
                print(f"  {issue}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
