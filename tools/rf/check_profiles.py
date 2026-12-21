from __future__ import annotations

import json
from pathlib import Path
from typing import Any

from tools.fixture_runtime import rf_runtime, runtime_identity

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
    runtime = runtime_identity()
    from nrfix.fixture.contract import load_contract
    from nrfix.fixture.session import load_session_profile
    from nrfix.resources import contract_path as bundled_contract_path
    from nrfix.resources import profile_path as bundled_profile_path

    print(f"nrfix={runtime['version']} sha256={runtime['sha256']}")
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
    reference = None
    for slot, path in inputs.items():
        name = f"multifunction-rf-v2-{slot}.json"
        contract_path = (
            PROJECT_ROOT / "tests/peripherals/nrf52840/firmware/contracts" / name
        )
        contract = load_contract(contract_path)
        try:
            plan = load_session_profile(contract, path)
        except ValueError as error:
            raise ValueError(f"multifunction profile {slot}: {error}") from error
        for group, local, bundled in (
            ("profiles", path, bundled_profile_path(name)),
            ("contracts", contract_path, bundled_contract_path(name)),
        ):
            if local.read_bytes() != bundled.read_bytes():
                raise ValueError(
                    f"multifunction profile {slot}: {group} differ from pinned nrfix inputs"
                )
        signature = (
            plan.characteristics,
            plan.notification_value,
            plan.require_local_name,
        )
        if reference is not None and reference != signature:
            raise ValueError("multifunction profile GATT semantics differ across slots")
        reference = signature
        print(f"profile={plan.profile_id} file={path.name} status=valid")
    print("provider_profile_isolation=passed")
    return 0


if __name__ == "__main__":
    with rf_runtime():
        raise SystemExit(main())
