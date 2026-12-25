"""Single-protocol Rust ``nrfix gatt`` owner for basic desktop/Tauri radio scenes."""

from __future__ import annotations

import argparse
import contextlib
import json
import uuid
from pathlib import Path
from typing import Any

from tests.peripherals.nrf52840 import slot_config
from tests.peripherals.nrf52840.nrfix_controller import (
    GattOwnerSpec,
    NativeGattOwner,
    require_clean_close,
)
from tools.desktop import scene_host
from tools.io.document import write_document
from tools.local_config import LOCAL_CONFIG_PATH, PROJECT_ROOT
from tools.scenes import plan_schema

SCENES = ("radio-connect", "radio-gatt", "radio-io", "radio-write-commit")


def _owner(
    *,
    inputs: Any,
    cli: Path,
    cli_pin: str,
    manifest: Path,
    manifest_pin: str,
) -> NativeGattOwner:
    return NativeGattOwner(
        GattOwnerSpec(
            cli=cli,
            cli_sha256=cli_pin,
            manifest=manifest,
            manifest_sha256=manifest_pin,
            port=inputs.port,
            probe_serial=inputs.probe_serial,
            seconds=180,
        )
    )


def run_case(
    root: Path,
    scene: str,
    binary: Path,
    *,
    browser: bool,
    cli: Path,
    cli_pin: str,
    manifest: Path,
    manifest_pin: str,
    config: Path,
) -> dict[str, Any]:
    if scene not in SCENES:
        raise ValueError(f"unsupported native basic scene: {scene}")
    plan = json.loads((PROJECT_ROOT / "tests/scenes" / f"{scene}.json").read_bytes())
    problems = plan_schema.validate_plan(plan, lane=plan_schema.TAURI)
    if plan.get("scene") != scene or problems:
        raise ValueError(f"invalid native basic scene {scene}: {problems}")

    root.mkdir(parents=True, exist_ok=False)
    inputs = slot_config.resolve_inputs(config, "a")
    plan["run_id"] = str(uuid.uuid4())
    if not browser:
        plan["sequenced_handoffs"] = False
    write_document(root / "plan.json", plan)

    owner = _owner(
        inputs=inputs,
        cli=cli,
        cli_pin=cli_pin,
        manifest=manifest,
        manifest_pin=manifest_pin,
    )
    try:
        owner.start()
        owner.wait_advertising(timeout=30)
        result = scene_host.run_host(root, binary, plan, browser=browser)
        if browser:
            receipt = result.get("receipt")
            observations = (
                receipt.get("observations") if isinstance(receipt, dict) else None
            )
            if not isinstance(observations, dict):
                raise RuntimeError("browser receipt missing observations map")
            for step in plan["steps"]:
                if step.get("op") != "read":
                    continue
                label = step["as"]
                if label not in observations or (
                    not step.get("optional") and observations[label] is None
                ):
                    raise RuntimeError(
                        f"browser receipt missing read observation {label!r}"
                    )
        close = require_clean_close(owner.finish(timeout=75), f"native {scene}")
        write_document(root / "native-basic.json", {"scene": scene, "close": close})
        return close
    except BaseException:
        with contextlib.suppress(OSError):
            write_document(
                root / "native-basic-debug.json",
                {
                    "scene": scene,
                    "lines": [{"kind": k, "line": v} for k, v in owner.raw_lines],
                },
            )
        raise
    finally:
        owner.close()


def run_batch(
    root: Path,
    binary: Path,
    *,
    browser: bool,
    scenes: tuple[str, ...],
    cli: Path,
    cli_pin: str,
    manifest: Path,
    manifest_pin: str,
    config: Path,
) -> None:
    results: list[dict[str, Any]] = []
    for scene in scenes:
        close = run_case(
            root / scene,
            scene,
            binary,
            browser=browser,
            cli=cli,
            cli_pin=cli_pin,
            manifest=manifest,
            manifest_pin=manifest_pin,
            config=config,
        )
        results.append({"scene": scene, "close": close})
    write_document(root / "native-basic-batch.json", {"scenes": results})
    print(f"native basic scenes passed: {','.join(scenes)}", flush=True)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    engine = parser.add_mutually_exclusive_group(required=True)
    engine.add_argument("--window", type=Path)
    engine.add_argument("--daemon", type=Path)
    parser.add_argument("--scene", choices=SCENES, action="append")
    parser.add_argument("--native-cli", type=Path, required=True)
    parser.add_argument("--native-cli-sha256", required=True)
    parser.add_argument("--native-manifest", type=Path, required=True)
    parser.add_argument("--native-manifest-sha256", required=True)
    parser.add_argument("--config", type=Path, default=LOCAL_CONFIG_PATH)
    args = parser.parse_args(argv)
    scenes = tuple(args.scene or SCENES)
    if len(set(scenes)) != len(scenes):
        parser.error("duplicate --scene")
    for name in ("native_cli", "native_manifest"):
        path = getattr(args, name)
        if not path.is_absolute():
            setattr(args, name, (PROJECT_ROOT / path).resolve())
    root = PROJECT_ROOT / ".work/desktop-radio" / f"native-basic-{uuid.uuid4()}"
    run_batch(
        root,
        (args.window or args.daemon).resolve(strict=True),
        browser=args.daemon is not None,
        scenes=scenes,
        cli=args.native_cli,
        cli_pin=args.native_cli_sha256,
        manifest=args.native_manifest,
        manifest_pin=args.native_manifest_sha256,
        config=args.config,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
