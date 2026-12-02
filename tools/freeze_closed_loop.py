"""The single source of truth for the ABI-freeze closed-loop checklist.

A freeze needs one complete run on one candidate: both platforms' managed scene sequences, the
Android native lanes and contract test, the six artifact consumers, the package docs, and the nine
reviewed snapshots. Most of that is device-gated, so it is deliberately **not** a CI job.

This module makes the checklist mechanical instead of prose:

- `plan` prints the ordered steps (human by default, `--json` for a machine).
- `offline` runs only the gates that need no device or toolchain today (the CI-adjacent part).

Device and artifact steps are **printed, never executed**. Each is one `just` recipe whose flags
its own lane owns, and the repository forbids silent device, radio, permission or firmware actions;
auto-running them from here would hide exactly the authorization a human has to give. Run the
printed command (see `docs/research/cross-cutting/abi-freeze-closed-loop-runbook.md`).

This script never decides a freeze and never writes outside stdout.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import subprocess
import sys
import time
from dataclasses import asdict, dataclass
from datetime import datetime, timezone
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parents[1]

_CONFIG_SCHEMA = 1

# Build outputs this repository's own recipes produce at stable paths. They are hashed when they
# exist (absent just means "not built here"), so a normal Android build is recorded without the
# human hand-copying a digest. Anything whose path is not fixed by a recipe (iOS `main.jsbundle`,
# `xctestrun`, a Peripheral receipt) is named explicitly in the config's `artifacts_from_files`.
DEFAULT_ARTIFACT_FILES: dict[str, str] = {
    "Android App APK": (
        "tests/consumers/react-native-bleng/android/app/build/outputs/apk/debug/app-debug.apk"
    ),
    "Android test APK": (
        "tests/consumers/react-native-bleng/android/app/build/outputs/apk/androidTest/debug/"
        "app-debug-androidTest.apk"
    ),
}


@dataclass(frozen=True)
class Step:
    """One ordered gate in the closed loop.

    `kind` is one of:
    - `offline`: no device or toolchain; `offline` runs these.
    - `artifacts`: builds/runs a staged-artifact consumer; needs Xcode/Android SDK, maybe a device.
    - `device`: drives a real phone/DK; a human supplies the lane's own flags.
    """

    key: str
    title: str
    kind: str
    base: tuple[str, ...]
    hint: str = ""

    def command(self) -> str:
        """The full command line, with the lane's required-argument hint appended."""
        rendered = " ".join(self.base)
        return f"{rendered} {self.hint}".rstrip() if self.hint else rendered


# Order matters: the safe snapshot/doc gates first, then the artifact consumers that build the
# candidate, then the device lanes, then the two 20-scene sequences last (they are the longest).
STEPS: tuple[Step, ...] = (
    Step(
        "snapshots-blehub",
        "BleHub reviewed API snapshots",
        "offline",
        ("pixi", "run", "just", "binding", "snapshot-check"),
    ),
    Step(
        "snapshots-bleng",
        "BLeng + supervisor reviewed API snapshots",
        "offline",
        ("pixi", "run", "just", "binding", "bleng-snapshot-check"),
    ),
    Step(
        "freeze-inventory",
        "Freeze inventory (incl. the derived D7 JS surface)",
        "offline",
        ("pixi", "run", "just", "binding", "freeze-inventory-check"),
    ),
    Step(
        "api-docs",
        "Package docs / example contract",
        "offline",
        (
            "pixi",
            "run",
            "python",
            "-m",
            "unittest",
            "-q",
            "tools.tests.react_native.test_api_docs",
        ),
    ),
    Step(
        "quickstart",
        "Quickstart example typecheck",
        "offline",
        ("pixi", "run", "just", "react-native", "quickstart-typecheck"),
    ),
    Step(
        "consumer-android-bleng",
        "Android BLeng artifact build (+ device ABI gate)",
        "artifacts",
        ("pixi", "run", "just", "ffi", "android-bleng-build"),
    ),
    Step(
        "rn-minified-release",
        "RN host minified release keeps the seam (offline APK + dex check)",
        "artifacts",
        ("pixi", "run", "just", "react-native", "formal-host-android-minify"),
    ),
    Step(
        "consumer-ios",
        "iOS BleHub artifact consumer (unsigned build)",
        "artifacts",
        ("pixi", "run", "just", "apple", "consumer-ios"),
    ),
    Step(
        "consumer-macos",
        "macOS BleHub artifact consumer",
        "artifacts",
        ("pixi", "run", "just", "apple", "consumer-macos"),
    ),
    Step(
        "consumer-bleng-macos",
        "macOS BLeng artifact consumer",
        "artifacts",
        ("pixi", "run", "just", "apple", "consumer-bleng-macos"),
    ),
    Step(
        "consumer-bleng-ios",
        "iOS BLeng artifact consumer (unsigned build)",
        "artifacts",
        ("pixi", "run", "just", "apple", "consumer-bleng-ios-unsigned"),
    ),
    Step(
        "android-native-contract",
        "Android native contract test",
        "device",
        ("pixi", "run", "just", "react-native", "formal-host-android-native-test"),
        "<serial>",
    ),
    Step(
        "android-native-notification",
        "Android native notification lane",
        "device",
        (
            "pixi",
            "run",
            "just",
            "react-native",
            "formal-host-android-native-notification",
        ),
        "<lane args>",
    ),
    Step(
        "android-native-multi-link",
        "Android native multi-link lane",
        "device",
        (
            "pixi",
            "run",
            "just",
            "react-native",
            "formal-host-android-native-multi-link",
        ),
        "<peer args>",
    ),
    Step(
        "android-native-adapter-transition",
        "Android native adapter-transition lane",
        "device",
        (
            "pixi",
            "run",
            "just",
            "react-native",
            "formal-host-android-native-adapter-transition",
        ),
        "<lane args>",
    ),
    Step(
        "android-native-permission-transition",
        "Android native permission-transition lane",
        "device",
        (
            "pixi",
            "run",
            "just",
            "react-native",
            "formal-host-android-native-permission-transition",
        ),
        "<lane args>",
    ),
    Step(
        "android-sequence",
        "Android managed 20-scene sequence (one run)",
        "device",
        ("pixi", "run", "just", "react-native", "formal-host-android-managed-sequence"),
        "<device/output args>",
    ),
    Step(
        "ios-sequence",
        "iOS managed 20-scene sequence (one run)",
        "device",
        ("pixi", "run", "just", "react-native", "formal-host-ios-managed-sequence"),
        "<device/output args>",
    ),
)

_KIND_TITLES = {
    "offline": "Offline (safe; `just freeze::closed-loop-offline` runs these)",
    "artifacts": "Artifact consumers (need Xcode/Android SDK; some need a device)",
    "device": "Device gates (real phone/DK; a human supplies each lane's flags)",
}


def _unique_keys() -> None:
    keys = [step.key for step in STEPS]
    if len(keys) != len(set(keys)):
        raise RuntimeError(f"duplicate step keys: {keys}")


def plan(*, as_json: bool = False) -> str:
    """The ordered checklist: human-readable Markdown by default, a JSON list when asked."""
    _unique_keys()
    if as_json:
        return json.dumps(
            [asdict(step) | {"command": step.command()} for step in STEPS], indent=2
        )
    lines = [
        "# ABI-freeze closed loop — ordered steps",
        "",
        "Run on **one candidate**. `offline` gates are safe and cheap; `artifacts`/`device` gates",
        "need toolchains/devices and are never auto-run. A skipped step is **not** a pass.",
        "Full prerequisites and the fingerprint table to record:",
        "`docs/research/cross-cutting/abi-freeze-closed-loop-runbook.md`.",
        "",
    ]
    for kind, title in _KIND_TITLES.items():
        steps = [step for step in STEPS if step.kind == kind]
        if not steps:
            continue
        lines += [f"## {title}", ""]
        for index, step in enumerate(steps, start=1):
            lines.append(f"{index}. **{step.key}** — {step.title}")
            lines.append(f"   - `{step.command()}`")
        lines.append("")
    return "\n".join(lines).rstrip() + "\n"


def offline() -> int:
    """Run only the `offline` steps, stopping at the first failure. Returns a process code."""
    for step in STEPS:
        if step.kind != "offline":
            continue
        print(f"=== {step.key}: {' '.join(step.base)}", flush=True)
        result = subprocess.run(list(step.base), cwd=PROJECT_ROOT, check=False)
        if result.returncode != 0:
            print(
                f"offline=FAILED step={step.key} code={result.returncode}",
                file=sys.stderr,
            )
            return result.returncode
    print("offline=passed")
    return 0


def _resolve_path(value: str) -> Path:
    """Resolve a caller path against the repository root, matching how the recipes run."""
    path = Path(value)
    return path if path.is_absolute() else PROJECT_ROOT / path


def _hash_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def collect_artifacts(
    artifacts: dict[str, str],
    from_files: dict[str, str],
    root: Path | None = None,
) -> dict[str, str]:
    """Merge recorded labels with sha256 of build outputs, without guessing private paths.

    - `artifacts` (label -> value) are kept verbatim (device serials, Peripheral identity, ...).
    - `DEFAULT_ARTIFACT_FILES` are hashed **only if present** (absent = not built here).
    - `from_files` (label -> repo-relative path) are hashed, and a missing one is recorded as
      `<missing: path>` so the gap is visible rather than silently absent.
    """
    base = PROJECT_ROOT if root is None else root
    collected = dict(artifacts)
    for label, relative in DEFAULT_ARTIFACT_FILES.items():
        path = base / relative
        if path.is_file() and label not in collected:
            collected[label] = f"sha256:{_hash_file(path)} ({relative})"
    for label, relative in from_files.items():
        path = base / relative
        if path.is_file():
            collected[label] = f"sha256:{_hash_file(path)} ({relative})"
        else:
            collected[label] = f"<missing: {relative}>"
    return collected


def _gated_steps() -> list[Step]:
    return [step for step in STEPS if step.kind != "offline"]


def init(out: Path) -> int:
    """Write a config template with every gated step's argv left `null` (fill or skip)."""
    if out.exists():
        print(f"{out} already exists; refusing to overwrite", file=sys.stderr)
        return 2
    template = {
        "schema": _CONFIG_SCHEMA,
        "steps": {step.key: None for step in _gated_steps()},
        "skip": [],
        "artifacts": {},
        "artifacts_from_files": {},
    }
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(template, indent=2) + "\n", encoding="utf-8")
    print(
        f"wrote {out}; fill each step's argv (`[]` means no args) or list it under skip",
    )
    return 0


@dataclass(frozen=True)
class Resolved:
    step: Step
    argv: tuple[str, ...]
    status: str  # ready | unresolved | skipped


def _load_config(
    path: Path,
) -> tuple[dict[str, object], set[str], dict[str, str], dict[str, str]]:
    data = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise TypeError("config must be a JSON object")
    steps = data.get("steps", {})
    skip = data.get("skip", [])
    artifacts = data.get("artifacts", {})
    from_files = data.get("artifacts_from_files", {})
    if not isinstance(steps, dict):
        raise TypeError("`steps` must be an object")
    if not isinstance(skip, list) or not all(isinstance(item, str) for item in skip):
        raise TypeError("`skip` must be a list of step keys")
    if not isinstance(artifacts, dict) or not all(
        isinstance(key, str) and isinstance(value, str)
        for key, value in artifacts.items()
    ):
        raise TypeError("`artifacts` must be an object of label -> value strings")
    if not isinstance(from_files, dict) or not all(
        isinstance(key, str) and isinstance(value, str)
        for key, value in from_files.items()
    ):
        raise TypeError(
            "`artifacts_from_files` must be an object of label -> path strings"
        )
    known = {step.key for step in STEPS}
    unknown = set(skip) - known
    if unknown:
        raise ValueError(f"`skip` names unknown steps: {sorted(unknown)}")
    # A key in `steps` that is not a real step would silently never run.
    unknown_steps = set(steps) - known
    if unknown_steps:
        raise ValueError(f"`steps` names unknown steps: {sorted(unknown_steps)}")
    return steps, set(skip), artifacts, from_files


def resolve(steps: dict[str, object], skip: set[str]) -> list[Resolved]:
    """Turn the config into the ordered argv per step, with an explicit status."""
    resolved: list[Resolved] = []
    for step in STEPS:
        if step.kind == "offline":
            resolved.append(Resolved(step, step.base, "ready"))
            continue
        if step.key in skip:
            resolved.append(Resolved(step, step.base, "skipped"))
            continue
        args = steps.get(step.key)
        if args is None:
            resolved.append(Resolved(step, step.base, "unresolved"))
            continue
        if not isinstance(args, list) or not all(
            isinstance(item, str) for item in args
        ):
            raise ValueError(
                f"steps[{step.key!r}] must be a list of strings (use [] for no args)"
            )
        resolved.append(Resolved(step, step.base + tuple(args), "ready"))
    return resolved


def _print_resolved(resolved: list[Resolved]) -> None:
    for item in resolved:
        print(f"[{item.status.upper():10}] {item.step.key}: {' '.join(item.argv)}")


def render_report(summary: dict[str, object], artifacts: dict[str, str]) -> str:
    """Render a run summary as a same-candidate closed-loop report (facts, not a freeze)."""
    lines = [
        f"# ABI-freeze closed loop: {summary['verdict']}",
        "",
        "A same-candidate closed-loop **record**, not a freeze announcement and not a Phase exit.",
        "Candidate facts only; re-run on the freeze candidate when hardware is ready.",
        "",
        f"- Started: `{summary['started']}`",
        f"- Finished: `{summary['finished']}`",
        "",
        "## Candidate artifacts",
        "",
    ]
    if artifacts:
        lines += ["| item | value |", "|---|---|"]
        for item, value in artifacts.items():
            lines.append(f"| {item} | `{value}` |")
    else:
        lines += [
            "Not recorded. Fill these from the runbook before this is evidence: Android App/test",
            "APK sha256; iOS App tree **and** `main.jsbundle` sha256 (compare by bundle, not tree);",
            "`xctestrun` sha256; Peripheral image digest + boot nonce + identity; device serials",
            "and OS versions.",
        ]
    lines += [
        "",
        "## Results",
        "",
        "| gate | kind | result | seconds | exit |",
        "|---|---|---|---|---|",
    ]
    for row in summary["steps"]:  # type: ignore[union-attr]
        exit_code = row["exit_code"]
        lines.append(
            f"| `{row['key']}` | {row['kind']} | {row['status']} | {row['seconds']} | "
            f"{exit_code if exit_code is not None else '—'} |"
        )
    lines += [
        "",
        "## Verdict rules",
        "",
        "- Same candidate only; a snapshot pass and a scene pass on different builds is not a loop.",
        "- Skip is not pass; any `skipped` row makes the run `incomplete`.",
        "- Managed scenes are `host_gate=pending`; 20/20 is not a host-gate pass.",
        "- No stress/soak is implied by the loop.",
        "",
        "Evidence roots and the fingerprint table:",
        "`docs/research/cross-cutting/abi-freeze-closed-loop-runbook.md`.",
        "",
    ]
    return "\n".join(lines)


def render_report_command(
    summary_path: Path, out: Path, artifacts_path: Path | None = None
) -> int:
    """Re-render a report from an existing summary JSON (plus optional artifacts JSON)."""
    try:
        summary = json.loads(summary_path.read_text(encoding="utf-8"))
        artifacts = (
            json.loads(artifacts_path.read_text(encoding="utf-8"))
            if artifacts_path is not None
            else {}
        )
    except (OSError, json.JSONDecodeError) as error:
        print(f"report error: {error}", file=sys.stderr)
        return 2
    if not isinstance(summary, dict) or not isinstance(summary.get("steps"), list):
        print(
            "summary must be a run summary object with a `steps` list", file=sys.stderr
        )
        return 2
    if not isinstance(artifacts, dict):
        print("artifacts must be a JSON object", file=sys.stderr)
        return 2
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(
        render_report(
            summary, {str(key): str(value) for key, value in artifacts.items()}
        ),
        encoding="utf-8",
    )
    print(f"report: {out}")
    return 0


def run(
    config: Path,
    *,
    execute: bool,
    report: Path | None = None,
    extra_skip: list[str] | None = None,
) -> int:
    """Dry-run (default) or execute the closed loop from a config. Fails closed."""
    try:
        steps, skip, artifacts, from_files = _load_config(config)
        skip |= set(extra_skip or [])
        resolved = resolve(steps, skip)
    except (OSError, ValueError, TypeError, json.JSONDecodeError) as error:
        print(f"config error: {error}", file=sys.stderr)
        return 2

    unresolved = [item for item in resolved if item.status == "unresolved"]
    if not execute:
        print(f"dry-run ({config}); pass --execute to run")
        _print_resolved(resolved)
        if unresolved:
            print(
                f"unresolved (fill args or skip explicitly): "
                f"{', '.join(item.step.key for item in unresolved)}",
                file=sys.stderr,
            )
        return 0

    if unresolved:
        print(
            "refusing to execute: unresolved device/artifact steps: "
            + ", ".join(item.step.key for item in unresolved),
            file=sys.stderr,
        )
        return 2

    started = datetime.now(timezone.utc)
    results: list[dict[str, object]] = []
    verdict = "complete"
    for item in resolved:
        if item.status == "skipped":
            results.append(
                {
                    "key": item.step.key,
                    "kind": item.step.kind,
                    "command": " ".join(item.argv),
                    "status": "skipped",
                    "seconds": 0.0,
                    "exit_code": None,
                }
            )
            verdict = "incomplete"
            continue
        print(f"=== {item.step.key}: {' '.join(item.argv)}", flush=True)
        begin = time.monotonic()
        code = subprocess.run(list(item.argv), cwd=PROJECT_ROOT, check=False).returncode
        seconds = round(time.monotonic() - begin, 3)
        results.append(
            {
                "key": item.step.key,
                "kind": item.step.kind,
                "command": " ".join(item.argv),
                "status": "passed" if code == 0 else "failed",
                "seconds": seconds,
                "exit_code": code,
            }
        )
        if code != 0:
            verdict = "failed"
            break
    finished = datetime.now(timezone.utc)

    summary = {
        "schema": _CONFIG_SCHEMA,
        "verdict": verdict,
        "started": started.isoformat(),
        "finished": finished.isoformat(),
        "steps": results,
    }
    out_dir = (
        PROJECT_ROOT
        / ".work"
        / "freeze-closed-loop"
        / started.strftime("%Y%m%dT%H%M%SZ")
    )
    out_dir.mkdir(parents=True, exist_ok=True)
    summary_path = out_dir / "summary.json"
    summary_path.write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    print(
        f"summary: {summary_path.relative_to(PROJECT_ROOT)} verdict={verdict}",
    )
    if report is not None:
        report.parent.mkdir(parents=True, exist_ok=True)
        report.write_text(
            render_report(summary, collect_artifacts(artifacts, from_files)),
            encoding="utf-8",
        )
        print(f"report: {report}")
    return {"complete": 0, "failed": 1, "incomplete": 3}[verdict]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="freeze_closed_loop",
        description="ABI-freeze closed-loop checklist and controlled runner. Default: plan.",
    )
    sub = parser.add_subparsers(dest="command")
    p_plan = sub.add_parser("plan", help="print the ordered checklist")
    p_plan.add_argument("--json", action="store_true")
    sub.add_parser("offline", help="run only the offline gates")
    p_init = sub.add_parser("init", help="write a config template")
    p_init.add_argument("--out", default=".work/freeze-closed-loop.json")
    p_run = sub.add_parser("run", help="dry-run or execute from a config")
    p_run.add_argument("--config", required=True)
    p_run.add_argument("--execute", action="store_true")
    p_run.add_argument("--report")
    p_run.add_argument("--skip", action="append", default=[], metavar="KEY")
    p_report = sub.add_parser("report", help="render a report from a summary JSON")
    p_report.add_argument("--summary", required=True)
    p_report.add_argument("--out", required=True)
    p_report.add_argument("--artifacts")

    args = parser.parse_args(argv)
    if args.command in (None, "plan"):
        print(plan(as_json=getattr(args, "json", False)), end="")
        return 0
    if args.command == "offline":
        return offline()
    if args.command == "init":
        return init(_resolve_path(args.out))
    if args.command == "run":
        report = _resolve_path(args.report) if args.report else None
        return run(
            _resolve_path(args.config),
            execute=args.execute,
            report=report,
            extra_skip=args.skip,
        )
    if args.command == "report":
        return render_report_command(
            _resolve_path(args.summary),
            _resolve_path(args.out),
            _resolve_path(args.artifacts) if args.artifacts else None,
        )
    parser.error(f"unknown command {args.command!r}")
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
