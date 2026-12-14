"""Enforce the active engine vocabulary, including untracked sources in a checkout."""

from __future__ import annotations

import re
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HISTORY = (
    "docs/testing/reports/",
    "docs/platform-api-reference/",
    "docs/architecture/bleng-recovery.md",
    "api-snapshots/",
    "CHANGELOG.",
)
# Research contains dated designs and quotations. Keep the maintained entry points under lint.
CURRENT_RESEARCH = (
    "docs/research/README",
    "docs/research/abi-freeze/abi-freeze-closed-loop-runbook.md",
    "docs/research/abi-freeze/abi-freeze-inventory.md",
    "docs/research/abi-freeze/abi-freeze-review-packet.md",
    "docs/research/cross-cutting/backend-ffi-seams.md",
    "docs/research/cross-cutting/testing-layer-responsibilities.md",
    "docs/research/integrations/packaging.md",
    "docs/research/integrations/native-package-channels.md",
)
# Match entire historical identifiers so a new tool cannot inherit an exception
# just by sharing a prefix or a file with a migration check.
RETIRED = re.compile(
    r"(?i:ble[-_ ]?hub|core[-_ ]?hub|observation[-_ ]?hub|(?:\b|_)hub(?=\b|_))"
    r"|(?<!Git)(?<!git)(?<=[a-z])Hub(?=[A-Z_]|\b)|\bHub[A-Z]|\bBLeng(?=[A-Z_]|\b)"
)
FIXTURE = re.compile(
    r"\b(?:BleHubMultiRf(?:V2)?(?:DK[AB]?)?|BleHubNrf52840B?|BleHubAttHoldDK|BleHubWatchdogDK|"
    r"blehub-nrf(?:52840)?-(?:att-read-hold|basic-gatt|indication|multifunction|watchdog)-v[12](?:-[ab])?|"
    r"CONFIG_BTTESTER_BLEHUB_ATTESTATION|BLEHUB_ATTESTATION_SHA256_SLOT_V1)\b"
)
EXCEPTIONS = {
    "just/react-native/mod.just": ("@blehub/react-native-internal",),
    "tools/clean_work.py": (
        "blehub/candidate",
        "blehub/bleng-uniffi",
        "blehub-uniffi-bindgen",
        "blehub-uniffi-production",
        "BleHubBlengHost.xcworkspace",
    ),
    "tools/rf/evidence.py": ('"blehub"',),
    "tools/tests/react_native/test_consumer_topology.py": (
        "@blehub/react-native-internal",
        "HybridBleHubProbe",
    ),
    "tools/tests/packaging/test_package_boundaries.py": (
        "blehub-uniffi",
        "blehub_uniffi",
        "blehub-android",
        "blehub-apple",
        "BleHubUniFfi",
        "BleHubApple",
    ),
    "tools/tests/packaging/test_package_dist.py": (
        ".blehub-fingerprint.json",
        "dev.blehub",
    ),
    "tools/tests/tauri/test_managed_rf_alignment.py": ("libblehub_legacy.so",),
    "tools/abi/snapshots.py": ("Reviewed BLeng",),
}


def violations(path: str, text: str) -> list[str]:
    hits = []
    for number, line in enumerate((path, *text.splitlines())):
        if not RETIRED.search(line):
            continue
        # Archived fixture data and installed binary identities are immutable. Runtime
        # profiles, apps and validators must not acquire the old advertisement names.
        if path.startswith(
            (
                "tests/conformance/",
                "tests/peripherals/nrf52840/firmware/images/",
                "tests/peripherals/nrf52840/tests/",
            )
        ) or path in {
            "tools/tests/rf/test_check_peripheral_profiles.py",
        }:
            line = FIXTURE.sub("", line)
        for old in EXCEPTIONS.get(path, ()):
            line = re.sub(rf"(?<![\w.-]){re.escape(old)}(?![\w.-])", "", line)
        if match := RETIRED.search(line):
            hits.append(f"{path}:{number} {match[0]}")
    return hits


class NamingTests(unittest.TestCase):
    def test_fixture_values_do_not_exempt_neighboring_identifiers(self):
        path = "tests/consumers/app.ts"
        self.assertFalse(violations(path, 'const peer = "RF-Test-A"'))
        self.assertTrue(violations(path, 'const peer = "BleHubMultiRfV2DKA"'))
        self.assertFalse(
            violations("tests/conformance/fixture.json", '"BleHubMultiRfV2DKA"')
        )
        for name in (
            "BleHubHost",
            "BLEHUB_ANDROID_ROOT",
            "CoreHub",
            "ObservationHub",
            "attach_hub",
            "attachHub",
            "my_hub_route",
            "observation_hub_state",
            "BlengHub",
            "BLengError",
            "BLeng",
        ):
            self.assertTrue(violations(path, f'const {name} = "RF-Test-A"'))

    def test_exception_does_not_allow_a_new_namespace(self):
        path = "tools/tests/packaging/test_package_dist.py"
        self.assertFalse(violations(path, 'group = "dev.blehub"'))
        self.assertTrue(violations(path, 'group = "dev.blehub.next"'))
        self.assertFalse(violations("README.md", "GitHub hosts BLEngine"))

    def test_active_paths_and_sources(self):
        files = (
            subprocess.check_output(
                ["git", "--no-pager", "ls-files", "-co", "--exclude-standard", "-z"],
                cwd=ROOT,
            )
            .decode()
            .split("\0")
        )
        failures = []
        for name in files:
            if name.startswith("docs/research/") and not name.startswith(
                CURRENT_RESEARCH
            ):
                continue
            if name.startswith(HISTORY) or name in {
                "LICENSE",
                "tools/tests/test_naming.py",
            }:
                continue
            path = ROOT / name
            if path.is_symlink() or not path.is_file():
                continue
            try:
                text = path.read_text(encoding="utf-8")
            except UnicodeDecodeError:
                text = ""
            failures.extend(violations(name, text))
        self.assertFalse(
            failures, "Retired names in active sources:\n" + "\n".join(failures)
        )
