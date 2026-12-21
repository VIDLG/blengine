"""Scripted native GATT interaction shared by CLI and PyO3 coordinator tests."""

import hashlib


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def gatt_plan(profile, inspection):
    initial = next(
        item["initial_value_hex"]
        for item in profile["services"][0]["characteristics"]
        if item["role"] == "read-only"
    )
    value = profile["notification_value_hex"]
    steps = []

    def reject(seq, action, op, role, before, requested):
        command = {
            "op": "fault",
            "operation": op,
            "role": role,
            "decision": "reject",
            "before": before,
            "requested": requested,
            "arm_ms": 5000,
            "hold_ms": 5000,
        }
        receipt = {
            "sequence": seq,
            "generation": 17,
            "database_epoch": 18 if seq == 4 else 17,
            "operation": op,
            "role": role,
            "outcome": "rejected",
            "att_code": 14,
            "after": before,
            "ticket_sha256": digest((action + "-ticket").encode()),
            "status_sha256": digest(action.encode()),
        }
        steps.append(
            (
                command,
                "reject-" + action,
                [
                    {"event": "armed", "sequence": seq},
                    {"event": "held", "sequence": seq},
                    {"event": "terminal", "receipt": receipt},
                ],
            )
        )

    def publish(seq, role, delivery):
        command = {"op": "publish", "role": role, "expect": delivery, "value": value}
        receipt = {
            "sequence": seq,
            "generation": 17,
            "database_before": 16 + seq,
            "database_after": 17 + seq,
            "role": role,
            "delivery": delivery,
            "value": value,
            "status_sha256": digest(delivery.encode()),
        }
        if seq == 1:
            receipt["transmission"] = {
                "observation": 41,
                "pdu_sequence": 31,
                "pdu_ms": 30,
                "completed_ms": 31,
            }
        steps.append((command, None, [{"event": "publication", "receipt": receipt}]))

    reject(1, "write", "write", "read-write", "5a", "530c")
    reject(2, "read", "read", "read-only", initial, "")
    reject(3, "enable", "ccc", "updates", "0000", "0100")
    publish(1, "updates", "notify")
    reject(4, "disable", "ccc", "updates", "0100", "0000")
    publish(2, "indications", "indicate")
    steps.append(({"op": "finish"}, None, [{"event": "finished"}, inspection]))
    return {"steps": steps, "exit": 0, "abort": 0}
