"""Compare two independently verified mobile matrices without publishing private evidence."""

from __future__ import annotations

import hashlib
import re
from pathlib import Path

from nrfix.btp.fault import status_from_document
from nrfix.fixture.session import RECEIPT_NAME

from tools.io.evidence_io import canonical, read_small, require, strict_json
from tools.rf import action_ledger, evidence, native_mobile, probe, run_status
from tools.rf.candidate_replay import _hex
from tools.rf.driver import _slug
from tools.rf.native_apple import operation_name
from tools.rf.receipt import decode_projection, require_same_json

MATRIX = "nrfix-native-mobile-matrix-v6"
SCENES = native_mobile.MATRICES[MATRIX]
HOSTS = {
    f"{surface}-{platform}": (platform, surface)
    for platform in evidence.MANAGED_PLATFORMS
    for surface in probe.HOSTS
}
# The reference firmware is reviewed independently of the candidate and its index.
CONTRACT = "46ea32e72f76808b695f97e4d1532b3d266b2ba8c7637763fe22f2ef5bea4266"
IMAGE = "b12fe8657545b81d5d7c9a0ff80e430daf0ea342be74899e327665d143f2645e"


def _directories(root: Path) -> set[str]:
    names = set()
    for entry in root.iterdir():
        require(not entry.is_symlink(), "linked evidence path")
        if entry.is_dir():
            names.add(entry.name)
    return names


def _only_run(parent: Path) -> Path:
    names = _directories(parent)
    require(len(names) == 1, "expected one run per scene or session")
    (name,) = names
    evidence._uuid(name, "invalid run directory")
    return parent / name


def _inventory(root: Path):
    """Pin the sealed scenes and the unsealed session files, excluding console logs."""
    root = evidence._path(root)
    require(_directories(root) == HOSTS.keys(), "unexpected mobile hosts")
    lanes = {}
    pins = {}
    for host, case in HOSTS.items():
        lane = root / host
        require(_directories(lane) == {*SCENES, "session"}, "incomplete mobile lane")
        session = _only_run(lane / "session")
        require((session / "session.json").is_file(), "missing session document")
        files, _, _ = evidence._snapshot(
            session, evidence._deadline(), extra_root_files=frozenset({"session.json"})
        )
        for row in files:
            pins[(session / row["path"]).relative_to(root).as_posix()] = row["sha256"]
        scenes = [_only_run(lane / scene) for scene in SCENES]
        for attempt in scenes:
            manifest = attempt / "manifest.json"
            raw = read_small(manifest, evidence.MAX_JSON_BYTES)
            pins[manifest.relative_to(root).as_posix()] = hashlib.sha256(
                raw
            ).hexdigest()
        lanes[case] = session, scenes
    return hashlib.sha256(canonical(pins)).hexdigest(), lanes


def inventory_only(root: Path) -> dict:
    fingerprint, lanes = _inventory(root)
    return {
        "status": "inventory_only",
        "zephyr_fingerprint": fingerprint,
        "hosts": len(lanes),
        "manifests": sum(len(scenes) for _, scenes in lanes.values()),
        "host_gate_status": "pending",
    }


def _ledger(text, history):
    omitted, entries = action_ledger.parse(text)
    require(omitted <= len(history), "missing ledger history")
    rows = []
    for index, (sequence, action, outcome, detail) in enumerate(entries, omitted + 1):
        require(sequence == index, "ledger gap")
        rows.append((action, outcome, detail))
    # In recovery, earlier per-cycle snapshots cover the evicted prefix.
    require(
        rows[: len(history) - omitted] == history[omitted:], "changed ledger history"
    )
    history[omitted:] = rows
    compact = []
    for row in history:
        if (
            row[:2] == ("scan-pull", "succeeded")
            and compact
            and compact[-1][:2] == row[:2]
        ):
            continue
        compact.append(row)
    return compact


def _app(scene, steps, receipt):
    """Project only checked App observations. Both drivers already verified every step echo."""
    frames = decode_projection({"steps": steps}, receipt)
    values, ledgers, branches, advertisements = {}, {}, [], []
    history = []
    for step, row in zip(steps, receipt["steps"], strict=True):
        if step["op"] == "read":
            key = step["as"]
            text = receipt["observations"][key]
            if step["id"] == "action-ledger":
                ledgers[key] = _ledger(
                    text, history if scene in probe.NATIVE_RECOVERY else []
                )
            elif step["id"] not in ("run-status", "rssi-value"):
                values[key] = text
        elif step["op"] == "waitAny":
            branch = str(row["observed"]["waitAny"])
            require(
                branch.isdigit() and int(branch) < len(step["any"]), "invalid branch"
            )
            branches.append(int(branch))
        elif step["op"] == "tapUntil" and step["until"]["id"] == "scan-latest":
            seen = row["observed"]["scan-latest"]
            advertisements.append(re.sub(r"\brssi=-?[0-9]+\b", "rssi", seen))
    return {
        "frames": frames,
        "values": values,
        "ledger": ledgers,
        "branches": branches,
        "advertisements": advertisements,
    }


def _native_fault(facts):
    ticket = facts.get("ticket")
    if ticket is None:
        return None
    (terminal,) = facts["terminals"]
    return (
        ticket["role"],
        ticket["operation"],
        ticket.get("before", terminal["after"]),
        ticket.get("requested", ""),
        terminal["after"],
        terminal["outcome"],
    )


def _managed_fault(record):
    proof = record.get("peer_hold")
    if proof is None:
        return None
    status = status_from_document(proof["firmware"])
    return (
        proof["arm"]["role"],
        operation_name(status.ticket.operation),
        status.before.hex(),
        status.observed.hex(),
        status.after.hex(),
        "read-completed" if proof["decision"] == "COMMIT" else "rejected",
    )


def _difference(case, native, zephyr):
    platform, surface, scene = case
    left, right = native["frames"], zephyr["frames"]
    require(left.keys() == right.keys(), "different status reads")
    fields = {key for key in native if key != "frames" and native[key] != zephyr[key]}
    for name, frame in left.items():
        fields.update(key for key in run_status.KEYS if frame[key] != right[name][key])
    if not fields:
        return None
    result = {
        "platform": platform,
        "surface": surface,
        "scene": scene,
        "fields": sorted(fields),
    }
    if scene == "link-facts" and "mtuWrites" in fields:
        for stack, frames in (("native", left), ("zephyr", right)):
            result[stack] = [frames[name]["mtuWrites"] for name in ("mtu", "mtuAfter")]
    return result


def _pair(inputs, binding, native_plan, result, plan, replay, installed, sdk):
    digest = "app_tree_sha256" if inputs["platform"] == "ios" else "apk_sha256"
    for key in ("platform", "device", "app_id", digest):
        require(result[key] == inputs[key], "different mobile host")
    require(
        native_plan.kind == replay.kind and native_plan.executor == replay.executor,
        "different driver",
    )
    close = result["fixture_close"]
    require(
        inputs["slot"] == "a"
        and binding["resource_identity"]
        == plan.resource_identity
        == close["resource_identity"]
        and binding["boot"] != close["boot_nonce"],
        "different board or reused boot",
    )
    require(
        plan.contract_sha256 == CONTRACT
        and installed["image_sha256"] == IMAGE != inputs["image_sha256"]
        and inputs["profile_sha256"] == plan.profile_sha256
        and inputs["sdk"] == sdk,
        "unexpected reference image, profile or SDK",
    )
    fresh = inputs["platform"] == "ios" and inputs["scene"] == "scan"
    require(replay._fresh_install is fresh, "unexpected installation plan")
    steps = replay._merged_steps()
    # Both receipts already matched their own canonical plan, including prompt budgets.
    shared = [step for step in steps if not (fresh and step["op"] == "answerAlert")]
    require_same_json(shared, native_plan.document["steps"], "paired App steps")
    return steps


def _claim(seen, value):
    require(value not in seen, "reused run or session")
    seen.add(value)


def compare(args, root: Path, pin: str) -> dict:
    pin = _hex(pin, "Zephyr fingerprint")
    fingerprint, lanes = _inventory(root)
    require(fingerprint == pin, "Zephyr fingerprint mismatch")
    probes = {}
    seen = set()
    differences = []
    boots = set()

    def collect(inputs, binding, plan, receipt, facts):
        case = inputs["platform"], inputs["surface"], inputs["scene"]
        if not probes:
            _claim(seen, binding["session_id"])
        _claim(seen, inputs["session_id"])
        _claim(seen, inputs["run_id"])
        app = _app(inputs["scene"], plan.document["steps"], receipt)
        app.update(trace=inputs["trace"], fault=_native_fault(facts))
        probes[case] = inputs, binding, plan, app

    matrix = native_mobile.verify_matrix(args, on_probe=collect)
    require(matrix["scope"] == MATRIX, "expected native v6 matrix")

    def check(attempt, result, plan, docs, replay):
        platform, surface = HOSTS[attempt.parent.parent.name]
        scene = attempt.parent.name
        case = platform, surface, scene
        require(
            attempt.name == result["run_id"] and replay._scene.name == scene,
            "misfiled scene",
        )
        _claim(seen, result["run_id"])
        inputs, binding, native_plan, native = probes.pop(case)
        manifest = strict_json(
            read_small(attempt / "manifest.json", evidence.MAX_JSON_BYTES)
        )
        installed = docs[f"fixture/{RECEIPT_NAME}"]["installed_identity"]
        steps = _pair(
            inputs,
            binding,
            native_plan,
            result,
            plan,
            replay,
            installed,
            manifest["nrfix"],
        )
        boots.add(result["fixture_close"]["boot_nonce"])
        require(len(boots) == 1, "Zephyr boot changed")
        receipt = docs[f"driver/scene-{_slug(scene)}.json"]["receipt"]
        zephyr = _app(scene, steps, receipt)
        zephyr.update(
            trace=docs["scan/result.json"]["observations"],
            fault=_managed_fault(docs["driver/record.json"]),
        )
        difference = _difference(case, native, zephyr)
        if difference:
            differences.append(difference)

    for (platform, _), (session, scenes) in lanes.items():
        _claim(seen, session.name)
        verify = (
            evidence.verify_ios_session
            if platform == "ios"
            else evidence.verify_android_session
        )
        verify(session, scenes, on_scene=check)
    require(
        not probes and _inventory(root)[0] == pin, "incomplete or changed reference"
    )
    return {
        "scope": "nrfix-mobile-comparison-v1",
        "status": "different" if differences else "matched",
        "hosts": matrix["hosts"],
        "pairs": matrix["runs"],
        "matched": matrix["runs"] - len(differences),
        "different": len(differences),
        "differences": differences,
        "zephyr_fingerprint": fingerprint,
        "host_gate_status": "pending",
    }
