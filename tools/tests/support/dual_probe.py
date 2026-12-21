"""Synthetic dual-link App receipts shared by mobile fixture tests."""

from copy import deepcopy

from nrfix import profile as nrf_profile

from tools.scenes import receipts


def pair_receipt(plan: dict) -> dict:
    read = nrf_profile.multifunction_profile("a").characteristic_for_role("read-only")
    value = f'char {read.uuid} read "{read.initial_value.decode()}" ({read.initial_value.hex(" ")})Read'
    tabs = ["2", "3"]
    seen = {
        "first_link": f"connection {tabs[0]}",
        "second_link": f"connection {tabs[1]}",
        "surviving_link": f"connection {tabs[1]}",
        "tabs": "\n".join(tabs),
        "first_value": value,
        "surviving_value": value,
    }

    def observation(step):
        if step["op"] == "handoff":
            return {"action": step["action"], "acknowledged": True}
        if step["op"] != "read" or step["as"] not in seen:
            return {}
        label = step["as"]
        if label == "tabs":
            texts = tabs.copy()
        elif step["id"] == "characteristic":
            texts = ["unrelated characteristic", seen[label]]
        else:
            texts = [seen[label]]
        return {
            "found": True,
            "count": len(texts),
            "texts": texts,
            "text": "\n".join(texts),
        }

    return {
        "run_id": plan["run_id"],
        "driver": "tauri",
        "scene": plan["scene"],
        "mode": "dashboard",
        "verdict": "passed",
        "resources": {
            "connections": 0,
            "pending_io": 0,
            "callbacks": 0,
            "peripherals": 0,
        },
        "steps": [
            {
                "index": i,
                "ok": True,
                "op": step["op"],
                "step": step.copy(),
                "observed": observation(step),
            }
            for i, step in enumerate(plan["steps"])
        ],
        "observations": seen,
    }


def native_receipt(plan: dict, driver: str) -> dict:
    read = nrf_profile.multifunction_profile("a").characteristic_for_role("read-only")
    records = []
    for index, step in enumerate(plan["steps"]):
        if step["op"] == "handoff":
            observed = {"handoff": step["action"]}
        else:
            phase = step["phase"]
            observed = {"phase": phase}
            if phase == "open":
                observed.update(a="link-1", b="link-2")
            if phase in ("readA", "leaveA"):
                observed["link"] = "link-1"
            if phase in ("finishB", "survivorB"):
                observed["link"] = "link-2"
            if phase in ("readA", "finishB", "survivorB"):
                observed["hex"] = read.initial_value.hex()
            if phase == "close":
                observed["zero"] = True
        records.append(
            {
                "index": index,
                "op": step["op"],
                "step": deepcopy(step),
                "ok": True,
                "observed": observed,
                "elapsed_ms": 1,
            }
        )
    return {
        "schema_version": receipts.SCHEMA_VERSION,
        "driver": driver,
        "run_id": plan["run_id"],
        "scene": plan["scene"],
        "verdict": "passed",
        "failure": None,
        "steps": records,
        "observations": {},
    }
