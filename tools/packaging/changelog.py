"""Parse, validate, draft, and render bilingual release notes from `CHANGELOG*.md`.

BLEngine keeps two mirrored Keep-a-Changelog files at the repository root:

- `CHANGELOG.md` (English — primary international release notes)
- `CHANGELOG.zh-CN.md` (Simplified Chinese — mirrored version headings)

When `tools/packaging/dist.py release` writes `dist/release/<version>/RELEASE.md`, it embeds the
English notes at the top of the GitHub Release body followed by a GitHub-native collapsible
`<details>` block containing the Chinese notes and a `Full Changelog` compare link.
"""

from __future__ import annotations

import argparse
import datetime
import re
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parents[2]
REPO_URL = "https://github.com/VIDLG/blengine"
CHANGELOG_EN = "CHANGELOG.md"
CHANGELOG_ZH = "CHANGELOG.zh-CN.md"

SECTION_HEADER_RE = re.compile(
    r"^##\s+\[(\d+\.\d+\.\d+)\]\s*-\s*(\d{4}-\d{2}-\d{2})\s*$"
)
ANY_RELEASE_HEADER_RE = re.compile(r"^##\s+\[([^\]]+)\]")
PLACEHOLDER_RE = re.compile(r"\b(?:TODO|TBD|FIXME)\b")
SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+$")


class ChangelogError(ValueError):
    """A changelog file is malformed or disagrees with `VERSION`."""


@dataclass(frozen=True)
class ChangelogEntry:
    """One dated `## [X.Y.Z] - YYYY-MM-DD` release section."""

    version: str
    date: str
    body: str


@dataclass(frozen=True)
class ReleaseNotes:
    """Bilingual release notes for one version plus its immediate predecessor."""

    version: str
    date: str
    en_body: str
    zh_body: str | None
    previous_version: str | None


def parse_changelog(text: str, *, source: str = CHANGELOG_EN) -> list[ChangelogEntry]:
    """Parse all dated `## [X.Y.Z] - YYYY-MM-DD` sections in top-down order."""
    entries: list[ChangelogEntry] = []
    seen: set[str] = set()
    current_version: str | None = None
    current_date: str | None = None
    buffer: list[str] = []

    def flush() -> None:
        if current_version is None or current_date is None:
            return
        body = "\n".join(buffer).strip()
        if not body:
            raise ChangelogError(
                f"{source}: section [{current_version}] has an empty body"
            )
        entries.append(
            ChangelogEntry(version=current_version, date=current_date, body=body)
        )

    for raw_line in text.splitlines():
        if raw_line.startswith("## ["):
            flush()
            buffer = []
            match = SECTION_HEADER_RE.match(raw_line)
            if match is None:
                header = ANY_RELEASE_HEADER_RE.match(raw_line)
                label = header.group(1) if header else raw_line
                if label.lower() == "unreleased":
                    current_version = None
                    current_date = None
                    continue
                raise ChangelogError(
                    f"{source}: invalid release heading {raw_line!r} "
                    "(expected `## [X.Y.Z] - YYYY-MM-DD`)"
                )
            version, date = match.group(1), match.group(2)
            try:
                datetime.date.fromisoformat(date)
            except ValueError as error:
                raise ChangelogError(
                    f"{source}: invalid ISO date {date!r} in [{version}]"
                ) from error
            if version in seen:
                raise ChangelogError(f"{source}: duplicate section [{version}]")
            seen.add(version)
            current_version = version
            current_date = date
            continue
        if current_version is not None:
            buffer.append(raw_line)

    flush()
    return entries


def find_release_notes(
    version: str, *, root: Path = PROJECT_ROOT
) -> ReleaseNotes | None:
    """Look up bilingual release notes for `version`, or `None` when not recorded."""
    en_path = root / CHANGELOG_EN
    if not en_path.is_file():
        return None
    en_entries = parse_changelog(
        en_path.read_text(encoding="utf-8"), source=CHANGELOG_EN
    )
    en_index = next(
        (idx for idx, item in enumerate(en_entries) if item.version == version),
        None,
    )
    if en_index is None:
        return None
    en_entry = en_entries[en_index]
    previous = (
        en_entries[en_index + 1].version if en_index + 1 < len(en_entries) else None
    )

    zh_body: str | None = None
    zh_path = root / CHANGELOG_ZH
    if zh_path.is_file():
        zh_entries = parse_changelog(
            zh_path.read_text(encoding="utf-8"), source=CHANGELOG_ZH
        )
        zh_entry = next((item for item in zh_entries if item.version == version), None)
        if zh_entry is not None:
            zh_body = zh_entry.body

    return ReleaseNotes(
        version=en_entry.version,
        date=en_entry.date,
        en_body=en_entry.body,
        zh_body=zh_body,
        previous_version=previous,
    )


def render_release_notes_markdown(
    notes: ReleaseNotes, *, repo_url: str = REPO_URL
) -> list[str]:
    """Render GitHub Release notes: English at top, Chinese in collapsible `<details>`."""
    lines = [
        "## What's Changed",
        "",
        notes.en_body,
    ]
    if notes.zh_body:
        lines += [
            "",
            "<details>",
            "<summary>中文更新说明（点击展开）</summary>",
            "",
            notes.zh_body,
            "",
            "</details>",
        ]
    if notes.previous_version:
        compare = f"{repo_url.rstrip('/')}/compare/v{notes.previous_version}...v{notes.version}"
        lines += [
            "",
            f"**Full Changelog**: [`v{notes.previous_version}...v{notes.version}`]({compare})",
        ]
    return lines


def check_changelog_sync(version: str, *, root: Path = PROJECT_ROOT) -> list[str]:
    """Verify `CHANGELOG.md` and `CHANGELOG.zh-CN.md` both cover `version` in lockstep."""
    errors: list[str] = []
    en_path = root / CHANGELOG_EN
    zh_path = root / CHANGELOG_ZH

    if not en_path.is_file():
        errors.append(f"missing {CHANGELOG_EN}")
    if not zh_path.is_file():
        errors.append(f"missing {CHANGELOG_ZH}")
    if errors:
        return errors

    try:
        en_entries = parse_changelog(
            en_path.read_text(encoding="utf-8"), source=CHANGELOG_EN
        )
    except ChangelogError as error:
        return [str(error)]

    try:
        zh_entries = parse_changelog(
            zh_path.read_text(encoding="utf-8"), source=CHANGELOG_ZH
        )
    except ChangelogError as error:
        return [str(error)]

    en_versions = [entry.version for entry in en_entries]
    zh_versions = [entry.version for entry in zh_entries]
    if en_versions != zh_versions:
        errors.append(
            f"{CHANGELOG_EN} versions {en_versions} != {CHANGELOG_ZH} versions {zh_versions}"
        )

    for label, entries in ((CHANGELOG_EN, en_entries), (CHANGELOG_ZH, zh_entries)):
        if not entries or entries[0].version != version:
            top = entries[0].version if entries else "<none>"
            errors.append(
                f"{label}: top release section is [{top}], expected [{version}]"
            )
            continue
        if PLACEHOLDER_RE.search(entries[0].body):
            errors.append(
                f"{label}: section [{version}] still contains TODO/TBD/FIXME placeholders"
            )

    if (
        en_entries
        and zh_entries
        and en_entries[0].version == zh_entries[0].version
        and en_entries[0].date != zh_entries[0].date
    ):
        errors.append(
            f"date mismatch for [{en_entries[0].version}]: "
            f"{CHANGELOG_EN}={en_entries[0].date} vs {CHANGELOG_ZH}={zh_entries[0].date}"
        )

    return errors


def _latest_tag(root: Path) -> str | None:
    result = subprocess.run(
        ["git", "tag", "-l", "v*", "--sort=-version:refname"],
        cwd=root,
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        return None
    tags = [line.strip() for line in result.stdout.splitlines() if line.strip()]
    return tags[0] if tags else None


def _commits_since(tag: str | None, root: Path) -> list[tuple[str, str]]:
    rev_range = f"{tag}..HEAD" if tag else "HEAD"
    result = subprocess.run(
        ["git", "log", rev_range, "--no-merges", "--pretty=format:%h\t%s"],
        cwd=root,
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        return []
    commits: list[tuple[str, str]] = []
    for line in result.stdout.splitlines():
        if "\t" not in line:
            continue
        sha, subject = line.split("\t", 1)
        commits.append((sha.strip(), subject.strip()))
    return commits


def render_draft(
    version: str,
    *,
    since_tag: str | None = None,
    root: Path = PROJECT_ROOT,
) -> str:
    """Summarize commits since `since_tag` (default: latest `v*` tag) and emit a draft template."""
    if not SEMVER_RE.match(version):
        raise ChangelogError(f"version must be strict X.Y.Z semver, got {version!r}")
    base_tag = since_tag if since_tag is not None else _latest_tag(root)
    commits = _commits_since(base_tag, root)
    today = datetime.datetime.now(tz=datetime.UTC).date().isoformat()

    grouped: dict[str, list[str]] = {
        "Added": [],
        "Changed": [],
        "Fixed": [],
        "Other": [],
    }
    for sha, subject in commits:
        lower = subject.lower()
        item = f"- {subject} (`{sha}`)"
        if lower.startswith("feat"):
            grouped["Added"].append(item)
        elif lower.startswith(("fix", "perf")):
            grouped["Fixed"].append(item)
        elif lower.startswith(("refactor", "docs", "chore", "ci", "build")):
            grouped["Changed"].append(item)
        else:
            grouped["Other"].append(item)

    lines = [
        f"# Changelog draft for v{version} (base: {base_tag or 'initial'}, commits: {len(commits)})",
        "",
        "Curate user-facing bilingual summaries into `CHANGELOG.md` and `CHANGELOG.zh-CN.md`",
        "before running `pixi run just package::bump-version " + version + "`.",
        "",
        f"## [{version}] - {today}",
    ]
    for heading in ("Added", "Changed", "Fixed", "Other"):
        if grouped[heading]:
            lines += ["", f"### {heading}", "", *grouped[heading]]
    if not commits:
        lines += ["", "_No commits found since " + (base_tag or "HEAD") + "._"]
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = parser.add_subparsers(dest="command", required=True)

    check_cmd = sub.add_parser(
        "check", help="verify CHANGELOG.md and CHANGELOG.zh-CN.md match VERSION"
    )
    check_cmd.add_argument("--version", default=None)
    check_cmd.add_argument("--root", type=Path, default=PROJECT_ROOT)

    render_cmd = sub.add_parser(
        "render", help="print the bilingual GitHub Release notes block for one version"
    )
    render_cmd.add_argument("version")
    render_cmd.add_argument("--root", type=Path, default=PROJECT_ROOT)

    draft_cmd = sub.add_parser(
        "draft", help="summarize commits since the latest tag as a changelog draft"
    )
    draft_cmd.add_argument("version")
    draft_cmd.add_argument("--since", default=None)
    draft_cmd.add_argument("--root", type=Path, default=PROJECT_ROOT)

    args = parser.parse_args(argv)
    root = args.root.resolve()

    if args.command == "check":
        version = args.version or (root / "VERSION").read_text(encoding="utf-8").strip()
        errors = check_changelog_sync(version, root=root)
        if errors:
            for err in errors:
                print(f"changelog_error={err}", file=sys.stderr)
            return 1
        print(f"changelog_sync=ok version={version}")
        return 0

    if args.command == "render":
        notes = find_release_notes(args.version, root=root)
        if notes is None:
            print(
                f"changelog_render=missing version={args.version}",
                file=sys.stderr,
            )
            return 1
        sys.stdout.write("\n".join(render_release_notes_markdown(notes)) + "\n")
        return 0

    try:
        sys.stdout.write(render_draft(args.version, since_tag=args.since, root=root))
    except ChangelogError as error:
        print(f"changelog_draft=failed reason={error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
