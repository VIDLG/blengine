from __future__ import annotations

import json
from pathlib import Path
from typing import Any

from tests.peripherals.nrf52840.fixture_profile import load_profile_view
from tools.fixture_runtime import (
    has_host_wheel,
    rf_runtime,
    runtime_identity,
    verify_all_target_wheels,
)

PROJECT_ROOT = Path(__file__).resolve().parents[2]
SCENARIO_ROOT = PROJECT_ROOT / "tests" / "conformance"
NRF_MULTIFUNCTION_PATH = (
    PROJECT_ROOT
    / "tests/peripherals/nrf52840/firmware/profiles/multifunction-rf-v2-b.json"
)
NRF_MULTIFUNCTION_A_PATH = (
    PROJECT_ROOT
    / "tests/peripherals/nrf52840/firmware/profiles/multifunction-rf-v2-a.json"
)
_EXPECTED_SLOT_IDENTITIES: dict[str, tuple[str, str, str]] = {
    "a": (
        "nrf52840-multifunction-v2-a",
        "RF-Test-A",
        "fd600000-0000-4000-8000-000000000000",
    ),
    "b": (
        "nrf52840-multifunction-v2-b",
        "RF-Test-B",
        "fd700000-0000-4000-8000-000000000000",
    ),
}


def load_profile(path: Path, *, evidence_only: bool = False) -> dict[str, Any]:
    """Read historical schemas only by explicit opt-in; discovery is v2-only."""
    raw = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(raw, dict):
        raise TypeError(f"{path.name}: profile root must be an object")
    document = raw
    if (
        type(document.get("schema_version")) is not int
        or document["schema_version"] != 1
    ):
        raise ValueError(f"{path.name}: schema_version must be 1")
    if not evidence_only and document.get("profile_id") not in {
        "nrf52840-multifunction-v2-a",
        "nrf52840-multifunction-v2-b",
    }:
        raise ValueError(f"{path.name}: evidence-only profile is not a live v2 fixture")
    services = document["services"]
    advertising = document["advertising"]
    if len(services) != 1:
        raise ValueError(f"{path.name}: exactly one root service is required")
    if advertising.get("service_uuids") != [services[0].get("uuid")]:
        raise ValueError(
            f"{path.name}: advertised service must be the single root service"
        )
    return document


def require_distinct(values: list[str], label: str) -> None:
    if len(set(values)) != len(values):
        raise ValueError(f"provider profiles must use distinct {label} values")


def main() -> int:
    if has_host_wheel():
        runtime = runtime_identity()
        print(f"nrfix={runtime['version']} sha256={runtime['sha256']}")
    else:
        for _target, version, digest in verify_all_target_wheels():
            print(f"nrfix={version} sha256={digest}")
    inputs = {"a": NRF_MULTIFUNCTION_A_PATH, "b": NRF_MULTIFUNCTION_PATH}
    profiles = [load_profile(path) for path in inputs.values()]
    require_distinct([item["profile_id"] for item in profiles], "profile_id")
    require_distinct(
        [item["advertising"]["local_name"] for item in profiles], "local name"
    )
    require_distinct(
        [item["services"][0]["uuid"].casefold() for item in profiles],
        "advertised/root service UUID",
    )

    try:
        import nrfix

        rust_load_profile = getattr(nrfix, "load_profile", None)
    except ImportError:
        rust_load_profile = None

    reference = None
    for slot, path in inputs.items():
        if callable(rust_load_profile):
            try:
                meta = rust_load_profile(path)
            except Exception as error:
                raise ValueError(f"multifunction profile {slot}: {error}") from error
            actual_identity = (
                meta["profile_id"],
                meta["local_name"],
                meta["primary_service_uuid"].casefold(),
            )
            if actual_identity != _EXPECTED_SLOT_IDENTITIES[slot]:
                raise ValueError(
                    f"multifunction profile {slot}: slot identity drift {actual_identity!r}"
                )
            signature = (
                tuple(
                    (
                        c["role"],
                        c["uuid"],
                        c["properties"],
                        c["initial_value_hex"],
                        tuple(
                            (d["uuid"], d["properties"], d["initial_value_hex"])
                            for d in c["descriptors"]
                        ),
                    )
                    for c in meta["characteristics"]
                ),
                meta["notification_value_hex"],
            )
            profile_id = meta["profile_id"]
        else:
            raw_doc = load_profile(path)
            view = load_profile_view(path)
            actual_identity = (
                view.profile_id,
                view.local_name,
                view.primary_service_uuid.casefold(),
            )
            if actual_identity != _EXPECTED_SLOT_IDENTITIES[slot]:
                raise ValueError(
                    f"multifunction profile {slot}: slot identity drift {actual_identity!r}"
                )
            allowed_char_keys = {
                "role",
                "uuid",
                "properties",
                "initial_value_hex",
                "descriptors",
            }
            for char in raw_doc["services"][0]["characteristics"]:
                unknown = sorted(set(char) - allowed_char_keys)
                if unknown:
                    raise ValueError(
                        f"multifunction profile {slot}: unknown characteristic field(s) {unknown!r}"
                    )
            signature = (view.characteristics, view.notification_value.hex())
            profile_id = view.profile_id
        if reference is not None and reference != signature:
            raise ValueError("multifunction profile GATT semantics differ across slots")
        reference = signature
        print(f"profile={profile_id} file={path.name} status=valid")
    print("provider_profile_isolation=passed")
    return 0


if __name__ == "__main__":
    if has_host_wheel():
        with rf_runtime():
            raise SystemExit(main())
    raise SystemExit(main())
