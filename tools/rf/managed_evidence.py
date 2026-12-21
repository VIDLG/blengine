"""Replay one complete native scene or sequence against its shared phone release."""

from __future__ import annotations

import hashlib
import stat
from contextlib import contextmanager
from pathlib import Path
from types import SimpleNamespace

from tools.io import evidence_io
from tools.io.evidence_io import EvidenceError, canonical, require, strict_json
from tools.rf import evidence, native_apple, native_binding, native_mobile
from tools.rf import sequence as seq
from tools.rf.candidate_compare import _checked
from tools.rf.candidate_replay import _hex, _match

SCOPE = "nrfix-native-managed-session-v1"
MATRIX_SCOPE = "nrfix-native-managed-matrix-v1"
RUST_SCOPE = "nrfix-native-managed-session-v2"
RUST_MATRIX_SCOPE = "nrfix-native-managed-matrix-v2"
QUICK_MATRIX_SCOPE = "nrfix-native-managed-quick-v1"
_INDEX_FIELDS = {
    "scope",
    "status",
    "host_gate_status",
    "mode",
    "platform",
    "surface",
    "session_id",
    "session_sha256",
    "selection",
    "worker_sha256",
    "binding_sha256",
    "runs",
    "boundaries",
}


@contextmanager
def _redacted(stage):
    # Paths, malformed JSON keys and even selector errors can name a private device.
    try:
        yield
    except Exception as error:  # noqa: BLE001 - private replay diagnostics stay local
        raise EvidenceError(
            f"invalid managed {stage} ({type(error).__name__})"
        ) from None


def session_pin(root: Path, session_id: str) -> str:
    """Pin the unique session's portable inventory, including its final release."""
    with _redacted("session"):
        evidence._uuid(session_id, "invalid session")
        parent = evidence._path(root / "session")
        session = parent / session_id
        require(list(parent.iterdir()) == [session], "expected one session")
        files, directories, _ = evidence._snapshot(
            session, evidence._deadline(), extra_root_files=frozenset({"session.json"})
        )
        # _snapshot skips the seal of a normal scene. A session has no such seal.
        require(
            not (session / "manifest.json").exists()
            and any(row["path"] == "session.json" for row in files),
            "unexpected session layout",
        )
        return hashlib.sha256(
            canonical({"files": files, "directories": directories})
        ).hexdigest()


def _selection(index):
    selection = index["selection"]
    require(
        type(selection) is dict
        and set(selection) == {"scene", "tier", "only"}
        and all(v is None or type(v) is str for v in selection.values()),
        "invalid selection",
    )
    scene, tier, only = selection["scene"], selection["tier"], selection["only"]
    if index["mode"] == "scene":
        require(scene in seq.ORDER and tier is None and only is None, "invalid scene")
        return (scene,)
    require(index["mode"] == "sequence" and scene is None, "invalid sequence")
    return seq.select_order(seq.select_tier(seq.ORDER, tier), only)


def session_header(args):
    options = native_binding.options(args)
    return {"scope": RUST_SCOPE if options else SCOPE, **options}


def _plan(index, args, root):
    header = session_header(args)
    native_mobile._b_options(args, False)
    require(
        not getattr(args, "zephyr", None)
        and type(index) is dict
        and set(index) == _INDEX_FIELDS | header.keys()
        and header.items() <= index.items()
        and index["status"] == "passed"
        and index["host_gate_status"] == "pending"
        and index["platform"] in evidence.MANAGED_PLATFORMS
        and index["surface"] in ("rn", "flutter", "tauri"),
        "foreign managed index",
    )
    evidence._uuid(index["session_id"], "invalid session")
    _hex(index["session_sha256"], "session")
    _hex(index["worker_sha256"], "worker")
    require(
        _hex(index["binding_sha256"], "binding") == args.binding[1], "wrong binding"
    )
    order = _selection(index)
    runs, boundaries = index["runs"], index["boundaries"]
    require(
        order
        and type(runs) is list
        and len(runs) == len(order)
        and type(boundaries) is list
        and len(boundaries) == len(order) + 1,
        "incomplete managed selection",
    )
    seen = {index["session_id"]}
    for scene, run in zip(order, runs, strict=True):
        require(
            type(run) is dict
            and set(run) == {"scene", "run_id", "manifest_sha256"}
            and run["scene"] == scene,
            "unexpected managed run",
        )
        evidence._uuid(run["run_id"], "invalid run")
        require(run["run_id"] not in seen, "reused run")
        seen.add(run["run_id"])
        _hex(run["manifest_sha256"], "manifest")
    edges = [
        (root / "boundaries" / f"{i:02d}.json", _hex(pin, "boundary"))
        for i, pin in enumerate(boundaries)
    ]
    native_mobile._distinct_edges(edges)
    return order, edges


def _inventory(root):
    # Cover changes to an earlier child while a later child is being checked.
    inventory = {"": evidence_io.identity(root.lstat())}
    for name, path, info in evidence_io.walk(root):
        require(path.name != "failed.json", "failed session")
        if stat.S_ISREG(info.st_mode):
            evidence_io.require_regular(info, evidence_io.MAX_FILE_BYTES)
        inventory[name] = evidence_io.identity(info)
    return inventory


def _layout(root, runs, edges, published):
    expected = {"session", "boundaries", *(run["scene"] for run in runs)}
    if published:
        expected.add("index.json")
    if (root / seq.JOURNAL_NAME).is_file():
        expected.add(seq.JOURNAL_NAME)
    require({p.name for p in root.iterdir()} == expected, "unexpected managed output")
    require(
        set((root / "boundaries").iterdir()) == {path for path, _ in edges},
        "unexpected boundaries",
    )
    for run in runs:
        folder = root / run["scene"]
        require(
            {p.name for p in folder.iterdir()} == {run["run_id"], seq.CONSOLE_NAME}
            and (folder / seq.CONSOLE_NAME).is_file()
            and (folder / run["run_id"]).is_dir(),
            "unexpected scene output",
        )


def _replay(index, args, root, edges, *, collect=None):
    common = None
    history = []
    snapshots = set()
    previous = None

    def remember(snapshot):
        require(snapshot not in snapshots, "reused snapshot")
        snapshots.add(snapshot)

    for i, run in enumerate(index["runs"]):
        child = SimpleNamespace(
            directory=root / run["scene"] / run["run_id"],
            pin=run["manifest_sha256"],
            swd=(*edges[i], *edges[i + 1], index["worker_sha256"]),
            source=args.source,
            binary=args.binary,
            image=args.image,
            binding=args.binding,
            **native_binding.options(args),
        )
        # The child verifies both pinned SWD receipts, the physical binding and
        # the actual App/lease release under the outer root on every replay.
        summary, inputs, operations = native_mobile.verify_managed_child(
            child, root, on_intermediate=remember
        )
        case = {
            **native_binding.result(args),
            "scope": native_mobile.MANAGED_SCOPE,
            "platform": index["platform"],
            "surface": index["surface"],
            "scene": run["scene"],
            "host_gate_status": "pending",
        }
        for record in (summary, inputs):
            _match({key: record[key] for key in case}, case)
        require(
            inputs["session_id"] == index["session_id"]
            and inputs["run_id"] == run["run_id"]
            and inputs["slot"] == "a"
            and inputs["status"] == "passed"
            and summary["binding_verified"] is True,
            "foreign managed child",
        )
        # All admitted inputs, including device, App digest, SDK and image,
        # must stay fixed except for the scene-local facts and opening snapshot.
        fixed = {
            key: value
            for key, value in inputs.items()
            if key not in ("scene", "run_id", "trace", "opening_snapshot_sha256")
        }
        opening = _hex(inputs["opening_snapshot_sha256"], "opening snapshot")
        generation = native_apple._uint(summary["generation"], 1)
        if previous is None:
            common = fixed
            first = generation
            remember(opening)
        else:
            _match(fixed, common)
            _match((generation, opening), previous)
        closed = native_apple._uint(summary["closed"], generation + 1)
        snapshot = _hex(summary["snapshot_sha256"], "closed snapshot")
        remember(snapshot)
        previous = closed, snapshot
        history.extend(operations)
    native_apple._distinct(history)
    if collect is not None:
        collect.update(common=common, snapshots=snapshots, operations=history)
    return first, closed, snapshot


def validate(index: dict, args, *, collect=None) -> dict:
    """Check the proposed index before publication, or replay it under verify()."""
    with _redacted("index"):
        root = evidence._path(args.directory)
        order, edges = _plan(index, args, root)
        pin = getattr(args, "pin", None)
        if pin is not None:
            _match(
                strict_json(_checked(root / "index.json", _hex(pin, "index"))), index
            )
    with _redacted("inventory"):
        before = _inventory(root)
        _layout(root, index["runs"], edges, pin is not None)
        _match(session_pin(root, index["session_id"]), index["session_sha256"])
    with _redacted("children"):
        first, closed, snapshot = _replay(index, args, root, edges, collect=collect)
    with _redacted("inventory"):
        _match(session_pin(root, index["session_id"]), index["session_sha256"])
        require(_inventory(root) == before, "managed evidence drift")
    return {
        "scope": index["scope"],
        **native_binding.result(args),
        "status": "passed",
        "host_gate_status": "pending",
        "mode": index["mode"],
        "platform": index["platform"],
        "surface": index["surface"],
        "scenes": list(order),
        "boundaries": len(edges),
        "generation": first,
        "closed": closed,
        "snapshot_sha256": snapshot,
        "binding_verified": True,
        "session_released": True,
    }


def verify(args) -> dict:
    """Replay the published index only with its independently supplied byte pin."""
    with _redacted("index"):
        path = evidence._path(args.directory) / "index.json"
        pin = _hex(args.pin, "index")
        index = strict_json(_checked(path, pin))
    result = validate(index, args)
    with _redacted("index"):
        _checked(path, pin)
    return result


def verify_matrix(matrix, args):
    """Replay six complete lanes in physical order, sharing only adjacent edges."""
    from tools.rf.probe import HOSTS

    with _redacted("managed matrix"):
        sessions = matrix["sessions"]
        tags = native_binding.tags(args)
        quick = matrix["scope"] == QUICK_MATRIX_SCOPE
        scope = (
            QUICK_MATRIX_SCOPE if quick else RUST_MATRIX_SCOPE if tags else MATRIX_SCOPE
        )
        order = seq.select_tier(seq.ORDER, "quick") if quick else seq.ORDER
        _match(matrix, {"scope": scope, **tags, "sessions": sessions})
        expected = {(p, s) for p in evidence.MANAGED_PLATFORMS for s in HOSTS}
        require(
            type(sessions) is list and len(sessions) == len(expected), "missing hosts"
        )
        root = evidence._path(args.directory)
        inventories = {}
        identifiers, snapshots, boundaries, apps = set(), set(), set(), set()
        phones = {}
        operations = []
        previous = None
        last_snapshot = None
        fixture = None
        for entry in sessions:
            directory = native_mobile._child(root, entry["directory"])
            pin = _hex(entry["index_sha256"], "session index")
            _match(entry, {"directory": directory.name, "index_sha256": pin})
            require(directory not in inventories, "reused session directory")
            child = SimpleNamespace(
                **(vars(args) | {"directory": directory, "pin": pin})
            )
            inventories[directory] = _inventory(evidence._path(directory))
            index = strict_json(_checked(directory / "index.json", pin))
            details = {}
            result = validate(index, child, collect=details)
            common, seen = details["common"], details["snapshots"]
            operations.extend(details["operations"])
            platform, surface = result["platform"], result["surface"]
            expected.remove((platform, surface))
            require(
                result["mode"] == "sequence"
                and tuple(result["scenes"]) == order
                and (
                    not quick
                    or index["selection"]
                    == {"tier": "quick", "scene": None, "only": None}
                ),
                "incomplete lane",
            )
            require(
                phones.setdefault(platform, common["device"]) == common["device"],
                "changed phone",
            )
            digest = "app_tree_sha256" if platform == "ios" else "apk_sha256"
            apps.add((common["app_id"], common[digest]))
            current = {
                key: common[key]
                for key in (
                    "candidate_manifest_sha256",
                    "image_sha256",
                    "native_sha256",
                    "host_manifest_sha256",
                    "profile_sha256",
                    "profile_bin_sha256",
                    "sdk",
                )
            } | {"worker_sha256": index["worker_sha256"]}
            if fixture is None:
                fixture = current
                opening = result["generation"]
            else:
                _match(current, fixture)
                _match((result["generation"], index["boundaries"][0]), previous)
                seen.remove(last_snapshot)
            require(snapshots.isdisjoint(seen), "reused session snapshot")
            snapshots.update(seen)
            edges = index["boundaries"]
            fresh = edges if previous is None else edges[1:]
            require(boundaries.isdisjoint(fresh), "reused session boundary")
            boundaries.update(fresh)
            previous = (result["closed"], edges[-1])
            last_snapshot = result["snapshot_sha256"]
            for key in (index["session_id"], *(run["run_id"] for run in index["runs"])):
                require(key not in identifiers, "reused session or run")
                identifiers.add(key)
        require(
            not expected and len(set(phones.values())) == 2 and len(apps) == 6,
            "missing independent hosts",
        )
        native_apple._distinct(operations)
        for directory, before in inventories.items():
            require(_inventory(directory) == before, "matrix drift during replay")
        _checked(args.index, args.pin)
        return {
            "scope": scope,
            **native_binding.result(args),
            "status": "passed",
            "host_gate_status": "pending",
            "sessions": len(sessions),
            "scenes": len(sessions) * len(order),
            "boundaries": len(boundaries),
            "generation": opening,
            "closed": previous[0],
            "snapshot_sha256": last_snapshot,
            "binding_verified": True,
            "session_released": True,
        }
