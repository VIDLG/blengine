"""Read the Tauri iOS app's bootstrap receipt back from a simulator.

The iOS app installs its BLE owner in `setup` (see `tests/consumers/tauri-bleng/src/lib.rs`) and records two
facts, one line each:

* `bootstrap=installed|error …` — the owner was (or was not) assembled and delivered;
* `adapter=<state>` — the first distinct answers the plugin fanned out on `bleng://adapter`,
  i.e. the platform's own statement about its radio.

This tool is the host side of that contract:

1. install the built `.app` (default: `tests/consumers/tauri-bleng/gen/apple/build/arm64-sim`),
2. launch it with the receipt variable set,
3. read the lines back out of the app's data container.

What it proves: the platform bootstrap ran, the Rust `AppleBackend` was constructed,
`Host::assemble_with` handed a live owner to the deferred plugin, and the supervisor's adapter
lane answered. What it does **not** prove: any radio behaviour — the simulator has no Bluetooth,
so the answer is `unsupported`, and only a physical device can produce `powered_on`.

`eprintln!` is not usable as the channel: SpringBoard detaches stdio, so a launch through
`simctl` (with or without `--console`) receives nothing.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path

from tools.scenes import receipts
from tools.tauri_mobile import product

# The build directory; the `.app` inside it is named by the config's `productName`, never by a
# literal here (a rename must not leave these tools pointing at the previous bundle).
APP_ROOT = Path("tests/consumers/tauri-bleng/gen/apple/build/arm64-sim")
CONF_PATH = Path("tests/consumers/tauri-bleng/tauri.conf.json")
RECEIPT_NAME = f"Documents/{receipts.TAURI.bootstrap_name}"

_PREFIX = re.escape(receipts.PREFIX)
VERDICT_RE = re.compile(rf"^{_PREFIX}bootstrap=(?P<verdict>\w+(?: .*)?)$", re.MULTILINE)
ADAPTER_RE = re.compile(rf"^{_PREFIX}adapter=(?P<state>\S+)$", re.MULTILINE)
# How long the launch may take to produce each fact. `setup` runs after the launch returns, and
# the adapter answer depends on the platform reporting its state.
BOOTSTRAP_WAIT = 20.0
ADAPTER_WAIT = 10.0
POLL = 0.25


class ReceiptMissing(RuntimeError):
    """The app launched but wrote no receipt (the variable never reached it)."""


def app_identifier(conf: Path = CONF_PATH) -> str:
    """The bundle identifier the built app declares (`tauri.conf.json`)."""
    return json.loads(conf.read_text(encoding="utf-8"))["identifier"]


def app_path(conf: Path = CONF_PATH) -> Path:
    """The built `.app`, preferring the space-stripped iOS patched bundle when present."""
    name = product.product_name(conf)
    compact = APP_ROOT / f"{name.replace(' ', '')}.app"
    if compact.is_dir():
        return compact
    return APP_ROOT / f"{name}.app"


def verdict(receipt: str) -> str:
    """The bootstrap verdict line, or `ReceiptMissing` when there is none."""
    match = VERDICT_RE.search(receipt)
    if match is None:
        raise ReceiptMissing(f"no bootstrap line in {receipt!r}")
    return match.group("verdict")


def adapter_state(receipt: str) -> str | None:
    """The last adapter state in the receipt, or `None` when the lane has not answered yet."""
    matches = ADAPTER_RE.findall(receipt)
    return matches[-1] if matches else None


def booted_device() -> str:
    """The one booted simulator, refusing to guess when the choice is ambiguous."""
    output = subprocess.run(
        ["xcrun", "simctl", "list", "devices", "booted", "-j"],
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    devices = [
        device
        for runtime in json.loads(output)["devices"].values()
        for device in runtime
        if device.get("state") == "Booted"
    ]
    if len(devices) != 1:
        raise SystemExit(
            f"expected exactly one booted simulator, found {len(devices)}; "
            "pass --device <udid>"
        )
    return devices[0]["udid"]


def _wait_for(path: Path, predicate, timeout: float) -> str:
    """Poll `path` until `predicate(text)` holds, returning the last text read."""
    deadline = time.monotonic() + timeout
    text = ""
    while time.monotonic() < deadline:
        if path.is_file():
            text = path.read_text(encoding="utf-8")
            if predicate(text):
                return text
        time.sleep(POLL)
    return text


def read_receipt(device: str, identifier: str) -> str:
    """Install, launch with the receipt variable, and read the file back."""
    app = app_path()
    if not app.is_dir():
        raise SystemExit(f"{app} does not exist; build it first (see the README)")
    subprocess.run(
        ["xcrun", "simctl", "uninstall", device, identifier],
        check=False,
        capture_output=True,
        text=True,
    )
    subprocess.run(
        ["xcrun", "simctl", "install", device, str(app)],
        check=True,
        capture_output=True,
        text=True,
    )
    subprocess.run(
        ["xcrun", "simctl", "launch", device, identifier],
        check=True,
        capture_output=True,
        text=True,
        env={**os.environ, "SIMCTL_CHILD_BLENG_BOOTSTRAP_RECEIPT": RECEIPT_NAME},
    )
    container = subprocess.run(
        ["xcrun", "simctl", "get_app_container", device, identifier, "data"],
        check=True,
        capture_output=True,
        text=True,
    ).stdout.strip()
    path = Path(container) / RECEIPT_NAME

    text = _wait_for(path, lambda current: "bootstrap=" in current, BOOTSTRAP_WAIT)
    if "bootstrap=" not in text:
        raise ReceiptMissing(f"{path} was not written")
    # The adapter answer arrives from the platform a moment later; its absence is reported, not
    # treated as a bootstrap failure.
    return _wait_for(path, lambda current: "adapter=" in current, ADAPTER_WAIT)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--device", default=None, help="simulator UDID (default: the booted one)"
    )
    parser.add_argument(
        "--app-id", default=None, help="bundle identifier (default: tauri.conf)"
    )
    args = parser.parse_args(argv)

    device = args.device or booted_device()
    identifier = args.app_id or app_identifier()
    try:
        receipt = read_receipt(device, identifier)
        result = verdict(receipt)
    except (ReceiptMissing, subprocess.CalledProcessError) as error:
        print(f"ios_bootstrap=missing detail={error}", file=sys.stderr)
        return 1
    adapter = adapter_state(receipt) or "not-observed"
    print(f"ios_bootstrap={result} adapter={adapter} device={device} app={identifier}")
    return 0 if result == "installed" else 1


if __name__ == "__main__":
    raise SystemExit(main())
