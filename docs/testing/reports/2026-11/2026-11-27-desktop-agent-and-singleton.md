# Desktop: a launchd agent owns the daemon, and a second start names the live owner (2026-11-27)

Candidate evidence for `PLAN.md` §5.7.1. Offline only: no radio, no signing, no TCC prompt,
and **no `launchctl` invocation** — loading a login item is a human step. Nothing under
`crates/` changed.

## Why this and not another BLE operation

The daemon form of the desktop lane ("start a local BLE server, attach a browser / editor
plugin") had two holes that no amount of protocol surface fixes:

1. **Lifecycle.** A terminal-launched daemon is the wrong responsible process for
   Bluetooth. macOS attributes a TCC grant to the *responsible* process, so a daemon a
   shell started inherits the terminal's grant — and dies with the shell. There was also
   no answer for "come back after a reboot".
2. **Single owner, unhelpfully.** §5.7.1 requires one enforced owner. The socket path was
   already a lock (a second `serve` failed closed), but the failure was a bare bind error
   that told the caller nothing about whether the file was a live daemon or stale garbage.

## What changed

### `bleng-desktop agent install | status | uninstall` (macOS)

`examples/desktop/cli/src/agent.rs` owns the declaration; `main.rs` owns the flags. The plist
records, **at install time**:

- the absolute, symlink-free path of the binary that ran `install`;
- `serve --backend <flag value>` — a restart cannot silently switch backends;
- a pinned socket at `~/Library/Application Support/blehub/desktop.sock`;
- `RunAtLoad` and `KeepAlive{SuccessfulExit:false}` (restart a crash, respect an
  intentional stop);
- `ProcessType Interactive` (launchd must not throttle Bluetooth callbacks as background
  work);
- `StandardOutPath` / `StandardErrorPath` under `~/Library/Logs/blehub/`.

`install` writes the file `0644`, creates the socket directory `0700` (that directory is the
access boundary, exactly as `bind` does), and prints — never runs — the two commands a person
uses:

```
launchctl bootstrap gui/$(id -u) "<plist>"
launchctl bootout gui/$(id -u)/dev.blehub.desktop
```

Writing the file is itself deliberate (`agent install`), reversible (`agent uninstall`), and
nowhere near a silent system change: launchd reads `~/Library/LaunchAgents` at login, so the
effect the user asked for is "the daemon exists at login", and it is undone by deleting one
file.

`agent status` reports **two** facts — the plist exists, and a daemon answers on the pinned
socket — instead of inferring one from the other. The second fact is the same probe the
daemon itself uses (below).

### A second `serve` names the live owner

`bind` is now async and, on `EADDRINUSE`, asks the owner who it is with one `hello` and one
`quit`:

```
<socket> is already in use by a running `bleng-desktop serve` (client c1, platform test, protocol v2);
use that daemon instead of starting a second owner
```

A path nothing answers on is reported as *possibly stale* and is **never deleted** — the
daemon still refuses to reclaim a file it did not create:

```
<socket> is already in use but nothing answered there; another `bleng-desktop serve` may own it,
or the file is stale (remove it or pass --socket)
```

The probe leaves no lease behind (verified: the same daemon still answers `hello`
afterwards).

### `BLENG_DESKTOP_SOCKET` closes the discovery gap

The agent's socket is deliberately *not* the `$TMPDIR` default, because launchd and a shell
can compute different temp directories (an ssh session differs) and a pinned, private path is
what makes the agent findable across reboots. To avoid making every command repeat
`--socket`, `default_socket_path()` now honours `BLENG_DESKTOP_SOCKET`, and `agent install` prints the
exact `export` line. That is the whole contract: one variable, documented, used by both
`serve` and every client command.

### One real defect found while testing

The first process-boundary test failed because macOS `temp_dir()` is `/var/folders/…`, and
`sockaddr_un.sun_path` holds only 104 bytes: the "obvious" socket path under a deep home
directory cannot be bound at all. Rather than discovering that as a launchd job that silently
restarts forever, `AgentPlan::validate()` refuses it at install time and names `--socket` in
the message. The tests use `/tmp` homes for the same reason.

## Evidence (offline)

- `bleng-desktop agent` unit tests (6): the declaration's keys and the absolute program, the
  backend recorded as an argument, `KeepAlive{SuccessfulExit:false}` and
  `ProcessType Interactive`, log paths, XML escaping of a home containing `&`/`<`, the
  `0700` socket directory and `0644` plist written into a temporary home, uninstall being
  idempotent, and an over-long socket path being refused **before** anything is written.
- Process boundary (`examples/desktop/cli/tests/cli_agent.rs`, 4, temporary `HOME`): install
  → the plist names the installing binary and the pinned socket → `status` says installed /
  no daemon → a daemon started with **only** `BLENG_DESKTOP_SOCKET` answers → `status --json` shows
  `"installed":true` and an owner string → uninstall removes the plist and leaves the socket
  → a second uninstall reports "no plist" instead of failing; `--directory` + `--json`; a
  second daemon on the agent's socket failing closed with the owner's name; and the file
  **parsed by `plutil`** (the parser launchd uses): `-lint` succeeds and the JSON round-trip
  yields exactly `Label`, `ProgramArguments` (`<binary>, serve, --backend, apple, --socket,
  <pinned socket>`), `RunAtLoad`, `KeepAlive.SuccessfulExit`, `ProcessType` and
  `StandardErrorPath`.
- `desktop::test` → 61 tests, `desktop::lint` clean (only the pre-existing
  `bleng-supervisor` dead-code warning).

## Not proven

- **A loaded job.** Nothing here runs `launchctl`, so "launchd starts it at login", "a crash
  is restarted", "the daemon holds its own TCC grant" and "the dashboard reaches the agent's
  socket from a browser" are all **unmeasured**. The declaration itself is verified as far as
  static evidence goes (`plutil -lint` + JSON round-trip), but a parsed plist is not a running
  job. They need one human step:
  `bleng-desktop agent install --backend apple` then `launchctl bootstrap`, then
  `bleng-desktop agent status` and a real scan.
- Anything about a real radio: the tests use the fake backend, and `desktop::scenes-radio`
  was not re-run (this slice does not touch the Apple backend link).
- Linux: `agent` refuses on non-macOS with a usage error. A systemd user unit is a separate
  design (and the Linux backend is still deferred).
