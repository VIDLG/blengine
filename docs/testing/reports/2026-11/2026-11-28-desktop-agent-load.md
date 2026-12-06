# Desktop: the launchd agent installed and loaded for real (2026-11-28)

Evidence for `PLAN.md` §5.7.1. This is the only part of the desktop lane that touches the
machine outside the repository, and it was run with the user's explicit instruction.

## What was done

```sh
bleng-desktop agent install --backend apple     # wrote ~/Library/LaunchAgents/dev.blehub.desktop.plist
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/dev.blehub.desktop.plist
bleng-desktop agent status
```

`launchctl print gui/$(id -u)/dev.blehub.desktop` reports `state = running`, the plist path, the
program (`…/.work/cargo-target/debug/bleng-desktop`), and both log paths. The job was started with
`launchctl kickstart -k` too, so this is a loaded job, not just a file.

## Two real findings

### 1. A debug build is the wrong thing to install, and any later `cargo build` breaks it

The first load pointed at `.work/cargo-target/debug/bleng-desktop` built **without** the
`apple-backend` feature (that feature is not the default). The daemon exited immediately:

```
blehub: the Apple backend is not linked into this build; rebuild with `--features apple-backend` …
```

KeepAlive restarted it (`runs = 7`, `last exit code = 1`) until the Apple-linked build was put
back by `desktop::apple-gate`. Any subsequent default-feature build overwrites the same path
again, so **an agent installed from a debug build is one `cargo build` away from a crash
loop**. A permanent install should point at a release build in a stable location.

Mitigation shipped with this note: `bleng-desktop agent status` now says, when the plist exists and
nothing answers, where the job's own output is
(`~/Library/Logs/blehub/stderr.log`) — the only place that explains *why*. The `install`
output already warned that the binary is a `.work` artifact.

### 2. The first start blocks on the Bluetooth consent prompt — a human step

With the Apple-linked binary in place, the job starts and then waits: there is no socket, the
process is alive with 0.05 s of CPU, and unified logging shows exactly one request:

```
tccd: AUTHREQ_PROMPTING: service=kTCCServiceBluetoothAlways,
      subject=Sub:{/Users/vision/projects/blehub/.work/cargo-target/debug/bleng-desktop}
```

That is the plan's "the first Bluetooth TCC prompt is a human step", observed instead of
assumed: TCP/IP-style inheritance from the terminal does **not** apply, because the launchd job
is a different responsible process. Until someone allows it (the dialog, or System Settings →
Privacy & Security → Bluetooth → `blehub`), the daemon cannot bind its socket.

Note for a permanent install: the TCC grant is keyed on the binary's code signature. An
unsigned binary rebuilt at the same path is a *new* identity, so the prompt returns. A stable
signing identity is the human step that makes the grant survive rebuilds.

## State left on the machine

- `~/Library/LaunchAgents/dev.blehub.desktop.plist` — installed.
- Job `dev.blehub.desktop` — loaded, `state = running`, blocked on the Bluetooth prompt.
- `~/Library/Logs/blehub/{stdout,stderr}.log` — created by launchd.
- `~/Library/Application Support/blehub/` — created `0700` for the pinned socket.

Undo, in one line each:

```sh
launchctl bootout gui/$(id -u)/dev.blehub.desktop
bleng-desktop agent uninstall
```

## What this proves and what it does not

Proved: the declaration is accepted by launchd, the job is supervised (restart on exit),
its output is captured, and its first start asks the system for Bluetooth permission — the
behaviour the design predicted, including the refusal to hold a socket until the grant exists.

Not proved: anything past the TCC decision. Once a person allows it, the daemon should bind,
`bleng-desktop agent status` should report an owner, and `bleng-desktop discover` through the agent's socket
should report real advertisements. That is a click away, but it is a click only a person can
make.

## Repo-side gate status after this run

- `desktop::test` 70 tests, `desktop::lint` clean apart from the pre-existing `bleng-supervisor`
  dead-code warning, `desktop::web-gate` (tsc, 21 unit tests, build), `desktop::web-e2e`
  **7** Playwright tests, `desktop::scenes` **11** window scenes (the new `cancel-connect`
  drives Cancel on a peer that never answers), and `radio-two-links` on both DKs.
