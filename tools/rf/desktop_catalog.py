"""Project only public scenario and profile vocabulary, never private test inputs."""

from __future__ import annotations

import argparse
import json

from tools.rf import spec
from tools.rf.check_profiles import (
    NRF_MULTIFUNCTION_A_PATH,
    NRF_MULTIFUNCTION_PATH,
    PROJECT_ROOT,
    load_profile,
)

OUTPUT = PROJECT_ROOT / "examples/desktop/cli/src/mcp/catalog.json"


def snapshot() -> str:
    profiles = []
    for path in (NRF_MULTIFUNCTION_A_PATH, NRF_MULTIFUNCTION_PATH):
        profile = load_profile(path)
        profiles.append(
            {
                "profile": profile["profile_id"],
                "roles": [c["role"] for c in profile["services"][0]["characteristics"]],
            }
        )
    tiers = {tier: spec.select_tier(spec.ORDER, tier) for tier in spec.TIERS}
    scenes = [
        {
            "name": name,
            "kind": spec.SCENES[name].kind,
            "role": spec.SCENES[name].characteristic_role,
            "tiers": [tier for tier, names in tiers.items() if name in names],
        }
        for name in spec.ORDER
    ]
    return json.dumps({"profiles": profiles, "scenes": scenes}, indent=2) + "\n"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true")
    args = parser.parse_args()
    source = snapshot()
    if args.write:
        OUTPUT.write_text(source, encoding="utf-8", newline="\n")
    elif OUTPUT.read_text(encoding="utf-8") != source:
        parser.error(
            "stale CLI catalog: review `python -m tools.rf.desktop_catalog --write`"
        )


if __name__ == "__main__":
    main()
