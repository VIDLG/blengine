"""Device-observed regressions for mobile fault receipt replay."""

import unittest

from tools.rf.receipt import IOS_DRIVER, require_plan_receipt


class IphoneFaultReceiptTests(unittest.TestCase):
    # Trigger: a fresh RN iPhone install echoed the 4.0 s alert budget as JSON 4.
    # Symptom: the cancellation scene failed at step 0 despite a matching receipt.
    # Provenance: 2026-12-15, sequence 40f0aef0, first row of scene-cancellation.json.
    # The envelope is reduced to this row and omits device and application identity.
    def test_regression_rn_ios_integral_timeout_echo_preserves_exact_step(self):
        row = {
            "elapsed_ms": 0,
            "index": 0,
            "observed": {"answered": False, "reason": "inproc-js"},
            "ok": True,
            "op": "answerAlert",
            "step": {
                "grace": 0.5,
                "op": "answerAlert",
                "rules": [
                    {
                        "buttons": ["允许", "Allow", "好", "OK"],
                        "match": ["本地网络", "Local Network"],
                    },
                    {
                        "buttons": ["允许", "Allow", "好", "OK"],
                        "match": ["蓝牙", "Bluetooth"],
                    },
                    {
                        "buttons": ["好", "OK"],
                        "match": [
                            "你的账户中有设备加入",
                            "device has been added to your account",
                        ],
                    },
                ],
                "timeout": 4,
            },
        }
        require_plan_receipt(
            {
                "schema_version": 1,
                "run_id": "observed",
                "driver": IOS_DRIVER,
                "scene": "cancellation",
                "verdict": "passed",
                "observations": {},
                "steps": [row],
            },
            driver=IOS_DRIVER,
            run_id="observed",
            scene="cancellation",
            steps=({**row["step"], "timeout": 4.0},),
        )
