# Host tooling tests

[English](README.md) · [简体中文](README.zh-CN.md)

`tools/tests/` is the single discovery root for all hardware-free Python tooling regressions. Its
subpackages mirror `tools/` 1-to-1:

- Root (`test_clean_work.py`, `test_layering.py`, `test_layout.py`, `test_loc.py`): workspace tier
  boundaries, acyclic `tools/` layering, `.work/` hygiene, and LOC accounting.
- `abi/`: API snapshots, RN/Tauri/Flutter API parity, freeze inventory, and closed-loop checklist.
- `desktop/`: desktop assets, bundle, icon, and window tooling.
- `io/`: bounded capture I/O, host command termination, and quiet runner.
- `packaging/`: dist packaging, versions, package boundaries, Android AAR, and Apple XCFramework.
- `platform/android/` & `platform/ios/`: SDK/ADB/CoreDevice drivers, leases, preflight, permissions,
  minification seam, and iOS state restoration contracts.
- `rf/`: unified mobile RF runners (`rn` / `tauri` / `flutter`), CLI, evidence, action ledger, scene semantics, sniffer, and
  peripheral profile checks.
- `scenes/`: cross-language handoff/receipt vocabularies, catalog, and plan schema.
- `react_native/`: RN-specific autolinking cache, SwiftPM assembly, API docs/site, topology,
  minification rules, and recipe wiring.
- `tauri/`: Tauri plugin JNI/minify/permissions, standalone workspace lock checks, Tauri API docs,
  and Tauri mobile bootstrap/scene alignment.
- `observed/`: regressions whose input came from a real device (intentionally separate population).
- `support/`: shared test fakes and harnesses (`coredevice_fake.py`, `permission_os_samples.py`,
  `recipes.py`, `scene_semantics_harness.py`).

It is not an RF gate and does not require installing mobile dependencies.

```sh
pixi run just test::tools
pixi run just test::tools-fixture
```

Pick one of the two commands. The combined run includes the full host suite plus the nRF fixture.
[`test_discovery.py`](test_discovery.py) checks that Python tests are reachable, filters share a
discovery root and the combined verification gate runs the ABI checks exactly once.

By default each process prints one summary and the path to its complete log under `.work/logs/`.
Each invocation gets a separate file. A failure includes a short excerpt and keeps its exit code.
To stream a diagnostic run directly, set `BLENG_VERBOSE=true` on that invocation.

`just test::tools` runs pytest with `-n auto --dist loadfile`: these cases are hardware-free and
file-independent, counts are identical to a serial run, and one module stays on one worker. It
accepts an optional `-k` name filter without changing discovery roots or installing dependencies.
An omitted/empty filter runs the full tooling suite; a filtered pass is only a targeted
regression, not a full pass.

Stable responsibility slices use the same canonical discovery and do not install dependencies or
touch a device:

```sh
pixi run just test::tools-android-safety
pixi run just test::tools-lifecycle
pixi run just test::tools-observed
```

These slices intentionally overlap at shared evidence/lease boundaries. Their counts must not
be added as a coverage claim. For one-off narrowing, the raw filter remains available:

```sh
pixi run just test::tools 'candidate or deadline'
BLENG_VERBOSE=true pixi run just test::tools lifecycle
```

Use canonical discovery from the repository root. Its direct equivalent for the full tooling suite is:

```sh
pixi run python -m pytest tools/tests -q -n auto --dist loadfile --durations=10
```

`just test::tools-fixture` deliberately stays on `unittest discover`: it also loads the peripheral
tree (`tests/peripherals/nrf52840`), which pytest must not collect.

Give the invoking process a bounded deadline. If a pytest filter matches no cases, exit code 5 is a failed selection. A timeout
is not a test failure or a suite pass: inspect the last named case and attempt-owned processes
before choosing a targeted diagnostic. Do not infer a hang from quiet output or automatically
extend the budget.

Do not use the old `-s tools/react_native` path (it contains implementation only), import a
`test_*.py` to obtain samples, or put the `tools` directory itself on `sys.path`. Imported tests
must have the single module identity `tools.tests.*`.

## Observed regressions

`observed/` is a separate population: its input is what a device once answered, and that is a
different kind of confidence from a payload written to reach a branch. Keeping them apart lets a
reader see at a glance which failures deserve a hunt for a code regression and which may just be
a brittle fixture.

- **Name**: `test_regression_<where>_<symptom>`. `test_` is what any runner collects; a bare
  `regression_` name is invisible to both `unittest` and `pytest` (five tests once never ran).
- **Comment above the test**: `Trigger:`, `Symptom:`, `Provenance:`; the provenance carries the
  day and a path that can be re-read (a `.work` run, a report, a log). No prompts, tokens or
  private identifiers.
- **Fixture**: inline when short; a real payload over ~30 lines lives beside the test or under
  `support/`, and is what the device actually wrote.
- **Contract**: a failing regression means the code is probably broken. Only replace one when the
  original behaviour was genuinely wrong, and keep the provenance trail in the new test.

`observed/test_population.py` enforces the population: every test in the directory carries that
name, `regression_` appears nowhere else, each one states the three facts with a dated
provenance, and each module says what its population is. It walks module-level functions as well
as class methods, so neither shape can slip past.

Observed fixtures live under `support/` (`coredevice_fake.py`) because synthetic contract tests
use the same phone stand-ins. A fake still answers through the lane's own validator, so a shape
change breaks both populations instead of drifting quietly in one.

## Progress journals

Every producer accepts `--progress-journal <path>` (default `<output>/progress.jsonl`) and
reports through `tools.rf.progress.ProgressReporter`. A sequence passes the same journal
to each scene, so one file shows `scene` / `finished` lines in order, including scenes a crash
interrupted. This is an observation for a human watching a long run: it is not admitted to the
evidence bundle and never participates in a verdict.

## Support ownership

- `tools/tests/support/`: shared tooling test fakes, permission samples, recipe dry-run helper,
  and scene semantics harness.
- `tests/peripherals/nrf52840/support/`: peripheral fixture marker samples, BTP emulators,
  synthetic fixture receipts, and provider resource mocks.

Support never imports a TestCase or another test module. Live host/provider code must not import
synthetic support. Keep single-use helpers near their tests; do not create a universal
`helpers.py`, duplicate the real protocol implementation, or weaken different test boundaries
into a shared always-successful fixture.

Two conventions hold across both populations. A test replaces exactly one seam: `stop()` in
`tools/io/host_command.py` owns the terminate→wait→kill sequence, and `sha256_file` in
`tools/io/evidence_io.py` owns file hashing. A fixture must go through the production parser it
stands in for (`ios_sdk.official_result`, `tools.rf.receipt.require_receipt`), never a test-only
decoder.

The [host tooling note](../../docs/research/react-native/react-native-host-tooling-architecture.md)
records production responsibilities.
