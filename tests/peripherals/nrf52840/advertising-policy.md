# Advertising lifecycle (declared policy)

BTP models advertising as a one-shot command: `start advertising` opens one window, a
connection clears the `ADVERTISING` setting, and nothing restarts it. That stays the
**default** (`one-shot`) because it is what the conformance DUT is supposed to do.

A fixture under a Central-side test is a different product: a real peripheral advertises
again when a link ends, and a test that wants a second connection must not race a host-side
re-advertisement. So the *policy* is a per-session declaration, carried by vendor opcode
`0x20` on BTP service `0xff`:

| Field | Meaning |
|---|---|
| `policy` | `one-shot` (firmware default) or `persistent` |
| `armed` | the host's declared intent: set by `start advertising`, cleared by `stop advertising`; a connection never changes it |
| `advertising` | the controller's actual state |
| `restarts` / `restart_failures` | how many disconnects the image resumed / failed to resume |
| `last_resume_error` | errno of the last failed resume (`0` when the last resume succeeded) |

Behaviour under `persistent`:

- a disconnect resumes **the same advertisement** (parameters and payload are retained by
  the firmware, because the BTP command buffer is reused);
- the resume runs from the system workqueue ~10 ms later, not inside the disconnect
  callback: with `CONFIG_BT_MAX_CONN=1` the connection object is still held there, so a
  connectable start fails with `-ENOMEM` (measured: `-12`);
- `start advertising` re-declares instead of failing with `-EALREADY`, and
  `stop advertising` withdraws the declaration (no resume on the next disconnect);
- every transition emits `NEW_SETTINGS`, and the counters above are returned by the same
  vendor command, so a host can prove the resume instead of inferring it from a scan.

The host declares it in the frozen session request (`advertising_policy`), and
`prepare_session` refuses `persistent` when the installed contract does not declare
`advertising-persistent-v1` — an old image fails at session creation, not 25 s into a scan.
`desktop_session.py` mints such a session for the desktop lane:

```text
pixi run just peripheral::nrf52840-desktop-session a
# or, from the desktop lane, one command that mints and starts it:
pixi run just desktop::radio-fixture a
```

One-shot remains what every other lane runs, so an existing flow's BTP conversation is
unchanged: a `one-shot` session never sends the policy command at all.
