"""Run only the named offline probes and require a pass for each exact filter."""

import os
import re
import subprocess
import sys


def run_group(cargo_args: list[str], *names: str) -> None:
    if (
        not names
        or len(set(names)) != len(names)
        or any(not name or name.startswith("-") for name in names)
    ):
        raise ValueError("expected distinct non-empty test names")
    # Capture test output separately from libtest status lines, including on success.
    verbose = os.environ.get("BLENG_VERBOSE") == "true"
    cargo = ["cargo", "test", "--locked", *cargo_args, "--lib"]
    if not verbose:
        cargo.append("--quiet")
    libtest = ["--ignored", "--format", "pretty", "--color", "never", "--show-output"]
    result = subprocess.run(
        [*cargo, "--", *libtest, "--exact", *names],
        stdout=subprocess.PIPE,
        text=True,
        check=False,
    )
    if verbose or result.returncode:
        print(result.stdout, end="", flush=True)
    result.check_returncode()
    # libtest exits successfully even when some or all filters matched nothing.
    statuses = result.stdout.partition("\nsuccesses:")[0]
    passed = re.findall(r"^test (\S+) \.\.\. ok$", statuses, re.MULTILINE)
    if sorted(passed) != sorted(names):
        if not verbose:
            print(result.stdout, end="", file=sys.stderr)
        raise RuntimeError(f"offline stress: expected {names}, passed {passed}")
    if not verbose:
        print(
            f"offline stress · {len(passed)} passed · {', '.join(name.split('::')[-1] for name in passed)}"
        )


if __name__ == "__main__":
    run_group(
        ["-p", "bleng"],
        "facade::tests::offline_stress::offline_stress_owner_link_held_reads_return_to_zero",
        "lanes::notification::tests::offline_stress_notification_bursts_at_both_limits",
    )
    run_group(
        ["-p", "bleng-server"],
        "serve::tests::offline_stress_reattach_does_not_accumulate_grace_tasks",
    )
    run_group(
        [
            "--manifest-path",
            "integrations/tauri-plugin-bleng/Cargo.toml",
            "--features",
            "dev-fake-backend",
        ],
        "tests::offline_stress_reopen_preserves_capacity_and_reclaims_lane_resources",
        "tests::offline_stress_gatt_epoch_bounds_unread_subscriptions",
    )
