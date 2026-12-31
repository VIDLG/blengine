"""The same App-side fault claims for a live driver and a sealed receipt replay."""

from __future__ import annotations

from tools.rf.observations import gatt, subscriptions
from tools.rf.observations.facts import SceneReadings, Target, require_fact


def derive(kind: str, reads: SceneReadings, target: Target) -> list[str]:
    require_fact(reads.first["projection"], "topology", "gattTarget", target["uuid"])
    match kind:
        case "cancellation":
            return gatt.cancellation(reads, target)
        case "write-reject":
            return gatt.write_reject(reads, target)
        case "ccc-enable-reject":
            return subscriptions.ccc_enable(reads, target)
        case "ccc-disable-reject":
            return subscriptions.ccc_disable(reads, target)
        case _:
            raise RuntimeError(f"no fault observation derivation for {kind!r}")
