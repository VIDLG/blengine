"""Cross-check a pair of pinned local Apple scene receipts without opening a device."""

from __future__ import annotations

import argparse
import hashlib
import json
import uuid
from pathlib import Path

from tools.fixture_runtime import pinned_wheel
from tools.io.evidence_io import canonical, read_small, require, strict_json
from tools.rf.candidate_apple import REJECT_WRITE, TESTS
from tools.rf.candidate_replay import _PROFILES, _hex


def _checked(path: Path, pin: str) -> bytes:
    raw = read_small(path)
    require(hashlib.sha256(raw).hexdigest() == pin, f"changed {path.name}")
    return raw


def _check_central(root: Path, report):
    session = report["session_id"]
    require(str(uuid.UUID(session)) == session, "invalid scene session")
    log = _checked(root / "host.log", report["log_sha256"])
    scene = report["scene"]
    require(scene in TESTS, "unknown scene")
    require(
        b"test result: ok. 1 passed" in log
        and log.splitlines().count(f"test {TESTS[scene][1]} ... ok".encode()) == 1,
        "wrong or failed Central test",
    )
    markers = ["disposed"]
    if scene == "cancellation":
        markers.extend(("discovered", "armed", "held", "cancelled"))
    else:
        markers.extend(
            (
                "subscription-enabled",
                "value-applied",
                "indication-enabled",
                "indication-applied",
            )
        )
        for action in ("write", "read", "enable", "disable"):
            markers.extend(
                f"reject-{action}{suffix}" for suffix in ("", "-armed", "-rejected")
            )
    for name in markers:
        require(
            read_small(root / name, limit=128) == session.encode(),
            f"foreign {name} marker",
        )


def _receipt(root: Path, pin: str, protocol: str):
    report = strict_json(_checked(root / "passed.json", pin))
    require(
        report["scope"] == "nrfix-apple-comparison" and report["protocol"] == protocol,
        "wrong physical run",
    )
    binding = strict_json(_checked(root / "binding.json", report["binding_sha256"]))
    close = strict_json(_checked(root / "close.json", report["close_sha256"]))
    _check_central(root, report)
    attempt = strict_json(read_small(root / "attempt.json"))
    require(
        attempt
        == {
            key: report[key]
            for key in ("scope", "slot", "scene", "protocol", "host_manifest_sha256")
        },
        "attempt drift",
    )
    require(
        binding["session_id"] == close["session_id"] == report["session_id"],
        "foreign fixture receipt",
    )
    _hex(binding["boot"], "boot", 32)
    resource = binding["resource_identity"]
    require(
        resource.startswith("jlink:")
        and resource[6:].isascii()
        and resource[6:].isdecimal()
        and not resource[6:].startswith("0"),
        "invalid DK binding",
    )
    resume = report["resume"]
    a, b = resume["before"], resume["after"]
    require(
        type(a) is type(b) is int and 0 <= a < b <= 65535 and b == a + 1,
        "invalid restart delta",
    )
    if protocol == "candidate":
        require(
            close["idle"] is True
            and type(close["restarts"]) is int
            and close["restarts"] == b == 1
            and type(close["generation"]) is int
            and 3 <= close["generation"] <= 0xFFFFFFFF,
            "candidate did not close",
        )
    else:
        require(
            close["advertising_inactive"] is True
            and close["resources_closed"] is True
            and close["resource_identity"] == resource
            and close["boot_nonce"] == binding["boot"]
            and type(close["supported_settings"])
            is type(close["current_settings"])
            is int
            and close["supported_settings"] & (1 << 10)
            and not close["current_settings"] & (1 << 10),
            "reference did not close",
        )
    return report, binding


def _initial_read(profile, role="read-only"):
    return next(
        item["initial_value_hex"]
        for item in profile["services"][0]["characteristics"]
        if item["role"] == role
    )


def _check_facts(report, profile):
    facts = report["facts"]
    initial = _initial_read(profile)
    cancel = report["scene"] == "cancellation"
    expected = (
        {"discovered": ("read-only", initial, "")}
        if cancel
        else {
            "reject-write": ("read-write", "5a", REJECT_WRITE.hex()),
            "reject-read": ("read-only", initial, ""),
            "reject-enable": ("updates", "0000", "0100"),
            "reject-disable": ("updates", "0100", "0000"),
        }
    )
    require(
        set(facts)
        == (
            set(expected) if cancel else set(expected) | {"notification", "indication"}
        ),
        "wrong scene steps",
    )
    digests = set()
    for step, values in expected.items():
        fact = facts[step]
        require(
            (fact["role"], fact["before"], fact["request"]) == values,
            "wrong operation binding",
        )
        digests.add(
            _hex(
                fact["ticket_sha256" if cancel else "status_sha256"], "operation digest"
            )
        )
    require(len(digests) == len(expected), "receipt reused across operations")
    if not cancel:
        notify, indicate = facts["notification"], facts["indication"]
        if report["protocol"] == "candidate":
            require(
                isinstance(notify, list)
                and len(notify) == 3
                and type(notify[2]) is int
                and 0 < notify[2] < 0xFFFFFFFF,
                "invalid publication epoch",
            )
            require(
                canonical([notify, indicate])
                == canonical([[1, 2, notify[2]], [2, 4, notify[2] + 1]]),
                "unconfirmed publication",
            )
        else:
            require(
                notify == indicate == profile["notification_value_hex"],
                "reference payload drift",
            )


def compare(
    candidate: Path,
    candidate_pin: str,
    reference: Path,
    reference_pin: str,
    host_manifest: Path,
):
    current, device = _receipt(candidate, candidate_pin, "candidate")
    old, original = _receipt(reference, reference_pin, "zephyr-v2")
    require(device["resource_identity"] == original["resource_identity"], "DK changed")
    require(
        current["session_id"] != old["session_id"]
        and device["boot"] != original["boot"],
        "reused session or boot",
    )
    for key in (
        "slot",
        "scene",
        "sdk",
        "central_sha256",
        "profile_sha256",
        "host_manifest_sha256",
    ):
        require(current[key] == old[key], f"different {key}")
    slot = current["slot"]
    require(slot in ("a", "b") and current["scene"] in TESTS, "unknown scene or slot")
    _, version, pin = pinned_wheel()
    require(current["sdk"] == {"version": version, "sha256": pin}, "unreviewed SDK")
    name = f"multifunction-rf-v2-{slot}.json"
    profile = strict_json(_checked(_PROFILES / name, current["profile_sha256"]))
    contract = strict_json(read_small(_PROFILES.parent / "contracts" / name))
    manifest = strict_json(_checked(host_manifest, current["host_manifest_sha256"]))
    require(
        contract["image_sha256"]
        == old["image_sha256"]
        != current["image_sha256"]
        == manifest["image_sha256"],
        "wrong image pairing",
    )
    for key in ("central_sha256", "image_sha256", "host_manifest_sha256"):
        _hex(current[key], key)
    for report in (current, old):
        _check_facts(report, profile)
    return {
        "scope": "nrfix-apple-pair",
        "scene": current["scene"],
        "slot": slot,
        "candidate": candidate_pin,
        "zephyr-v2": reference_pin,
        "central_sha256": current["central_sha256"],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for key in ("candidate", "reference"):
        parser.add_argument(
            "--" + key, nargs=2, required=True, metavar=("DIRECTORY", "PASS_PIN")
        )
    parser.add_argument("--host-manifest", type=Path, required=True)
    args = parser.parse_args()
    print(
        json.dumps(
            compare(
                Path(args.candidate[0]),
                args.candidate[1],
                Path(args.reference[0]),
                args.reference[1],
                args.host_manifest,
            ),
            sort_keys=True,
        )
    )


if __name__ == "__main__":
    main()
