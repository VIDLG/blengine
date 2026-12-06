# Rust Android backend: one fixture session, six mobile radio plans

Date: 2026-11-30. Candidate: the worktree after the shared-infrastructure extraction
(`crates/blehub-backend`) and the `handoff` vocabulary consolidation.

Scope: `pixi run just tauri::android-rust-radio` — one provider-owned nRF52840 session, six plans
on the real phone, every launch through `--backend android-rust`. This is the first time these
plans ran back to back on the Rust Android backend instead of one scene per run.

## Result

`radio_sequence_status=0`; the fixture stopped cleanly afterwards.

| Plan | Verdict | What it proved |
|---|---|---|
| `mobile-radio-scan-company` | passed | the company-id predicate reaches the platform scanner: only the fixture matched `89` |
| `mobile-radio-scan` | passed | an unfiltered scan observes the room and the fixture |
| `radio-gatt` | passed | the lane-neutral plan the macOS window runs: scan, connect, 21 characteristics discovered, `fff30000` read as `42 6c 65 48 75 62`, disconnect |
| `mobile-radio-adopt-platform` | passed | `platform adoption answered key=1 expected=1 matches=yes` — one inventory key re-addressed as a capability |
| `mobile-radio-descriptor` | passed | the peer's CCCD read `00 00` before and `01 00` after the App's own subscription |
| `mobile-radio-notify` | passed, `notification=applied` | the fixture's `notification` coordination wrote the value only after the App subscribed |

The coordination directory ends with all four markers (`subscription-enabled`, `value-applied`,
`subscription-disabled`, `post-disable-triggered`), so the notification is the peer's own write
after the App's subscribe, and the unsubscribe is the peer's fact too.

Session: `resource_identity=jlink:1050252028`, `advertising_policy=persistent`,
`profile_sha256=149499652e…`, `contract_sha256=8157d96f…` (the multifunction v2 profile, no
re-flash).

## The finding: Android's scan throttle, not a missing peer

The first run of the same script failed at `mobile-radio-notify`, step 4 (`wait advertisement
contains "BleHubMultiRfV2DK"`), with `{"count":0,"found":false,"text":"","texts":[]}` for the full
30 s.

That empty list is the diagnosis. The list was not "the fixture is absent" — it contained no
advertisement at all, not even the ~20 ambient peers every other plan in that run saw. Android
throttles one app to **five scans per 30 s window** (`ScanManager`); the harness launches a fresh
app per plan, so six plans back to back perform six scans inside that window and the sixth is
silently dropped, with no error from `startScan` and no ledger line that says "throttled".

The recipe now spaces the launches by 10 s (`gap` in `android-rust-radio`), which keeps at most
three scans in any 30 s window. The gap is scheduling, not evidence — every plan still proves its
own facts.

A related trap the same run exposed: the empty-list signature is easy to misread as "the peer was
still linked from the previous plan and therefore not advertising". It was not — a peer that is
linked leaves the ambient rows in place. When a scan shows *nothing*, suspect the scanner first.

## Tooling change in the same round

`handoff` action names lived in two places (the Tauri driver's table and the plan validator's
frozen set), so a marker added for one lane failed the other: `tools.tests.tauri_mobile.
test_scene_plans` rejected `peer-withdrawn` / `peer-returned` for two steps of
`mobile-radio-auto-connect.json` although the driver executed them. They are now one file,
`tools/scenes/handoffs.json`, which `tools/scenes/plan_schema.py` loads and
`tests/consumers/tauri-bleng/src/scene.rs` embeds at compile time (`include_str!`). Each entry
keeps its `acked` flag, so the fixture's acknowledgement requirement is data, not a second table in
the driver.

The names themselves were then made to say which kind they are (the two names above are the ones
this run used; the vocabulary was renamed the same day, and this report keeps the spellings it
observed):

- a **gate** names the state the App has reached and the peer waits for it — `subscription-enabled`,
  `subscription-disabled`, `connected`;
- an **acked action** is an imperative to the peer — `peer-withdraw`, `peer-return` (were
  `peer-withdrawn` / `peer-returned`), so `<action>-applied` reads as "the withdrawal was applied".

`connected` was tried as `link-up` and reverted: the fixture's `passive-disconnect` coordination is
also driven by the Apple probe lanes (`tools/apple/bleng_ios_backend.py`,
`tests/hil/apple/macos`), so renaming it in the scene lane alone would fork one shared marker into
two names. A gate keeps the name every producer already writes.

## What this does not prove

- Nothing about the iOS Rust backend or the RN lane.
- Nothing about companion association, advertisement service-data sections or bonding — still
  `NotSupported` / deliberately unrun on this backend.
- `mobile-radio-auto-connect` was not part of this sequence; its own run is
  `tauri::android-auto-connect`.
- The plans assert the App's surface and the peer's own markers. `passed` here is not a claim about
  ABI, resource-zero or a release.
