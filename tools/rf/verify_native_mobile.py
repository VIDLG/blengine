"""Recheck a managed session, mobile probe or matrix, or compare with Zephyr offline."""

import argparse
import json
import sys
from pathlib import Path

from tools.fixture_runtime import rf_runtime
from tools.rf import native_binding


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("directory", type=Path, nargs="?")
    parser.add_argument("--pin")
    for name in ("source", "binary", "image", "b-source", "b-image"):
        parser.add_argument("--" + name, type=Path)
    parser.add_argument("--binding", nargs=2, metavar=("PATH", "PIN"))
    parser.add_argument("--b-binding", nargs=2, metavar=("PYTHON_RUN", "PIN"))
    native_binding.add_option(parser)
    parser.add_argument(
        "--zephyr",
        nargs="+",
        metavar=("ROOT", "SHA256"),
        help="--zephyr ROOT inventories only. Add its published SHA256 and native --index inputs to compare.",
    )
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--managed",
        action="store_true",
        help="verify directory/index.json and its entire managed session",
    )
    mode.add_argument(
        "--index", type=Path, help="verify all six hosts with the pinned matrix index"
    )
    swd = ("BEFORE", "PIN", "AFTER", "PIN", "WORKER_PIN")
    mode.add_argument("--swd", nargs=5, metavar=swd)
    parser.add_argument("--b-swd", nargs=5, metavar=swd)
    args = parser.parse_args()
    second = (args.b_source, args.b_image, args.b_binding)
    if native_binding.options(args):
        names = [arg.split("=", 1)[0] for arg in sys.argv[1:] if arg.startswith("--")]
        if len(names) != len(set(names)):
            parser.error("repeated native argument")
        if not (args.managed or args.index) or any((args.zephyr, *second, args.b_swd)):
            parser.error(
                "--binding-kind requires a single-DK managed session or matrix"
            )
    if args.managed and any((args.zephyr, *second, args.b_swd)):
        parser.error("--managed cannot be combined with --zephyr or --b-* options")
    if any((*second, args.b_swd)) and (
        not all(second) or args.zephyr or bool(args.b_swd) != bool(args.swd)
    ):
        parser.error(
            "dual native verification requires --b-source, --b-image and --b-binding, with --b-swd only alongside --swd and without --zephyr"
        )
    inventory = args.zephyr and len(args.zephyr) == 1
    if inventory:
        if any(
            value is not None
            for key, value in vars(args).items()
            if key not in ("zephyr", "managed")
        ):
            parser.error("comparison requires --zephyr ROOT SHA256")
    else:
        if any(
            getattr(args, name) is None
            for name in ("directory", "pin", "source", "binary", "image", "binding")
        ):
            parser.error(
                "native verification requires directory, --pin, --source, --binary, --image and --binding"
            )
        if not (args.managed or args.index or args.swd):
            parser.error("expected --managed, --index or --swd")
        if args.zephyr and (len(args.zephyr) != 2 or not args.index):
            parser.error("comparison requires --index and --zephyr ROOT SHA256")
    try:
        with rf_runtime():
            if args.managed:
                from tools.rf import managed_evidence

                result = managed_evidence.verify(args)
            elif args.zephyr:
                from tools.rf.mobile_compare import compare, inventory_only

                root = Path(args.zephyr[0])
                result = (
                    inventory_only(root)
                    if inventory
                    else compare(args, root, args.zephyr[1])
                )
            else:
                from tools.rf.native_mobile import verify, verify_matrix

                result = verify_matrix(args) if args.index else verify(args)
    except Exception as error:  # noqa: BLE001 - keep private App and device details local
        raise SystemExit(
            f"mobile verification failed ({type(error).__name__})"
        ) from None
    print(json.dumps(result, sort_keys=True))
    if result.get("status") == "different":
        raise SystemExit(1)


if __name__ == "__main__":
    main()
