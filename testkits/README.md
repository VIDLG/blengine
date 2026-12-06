# `testkits/` — test doubles and test support

A **testkit** is reusable support code for tests: the doubles, fixtures and contract probes that
several crates and lanes share. This tier exists so that code has an honest home — it is neither a
product library (`crates/`), nor an adapter (`integrations/`), nor a test lane (`tests/`).

| Entry | What it is | Who may use it |
|---|---|---|
| [`bleng-testkit`](bleng-testkit/README.md) | Rust `BleBackend` conformance prober (and re-export of `backends/in-memory`'s `environment`) | engine crates as **dev-dependencies** |

### Why `bleng-testkit`

`bleng-testkit` implements `bleng_core::BleBackend` scripted scenarios (`ScenarioBackend`) and
asserts backend conformance (`BackendConformanceTracker`), unified under the `bleng-*` crate family.

## Is a separate `testkits/` tier normal?

Yes, and it is the common Rust shape in large workspaces. Cargo has no tier concept, so projects
put shared test support wherever it reads best: `tokio-test`, `tracing-mock` and `libp2p-test-util`
are separate crates; many monorepos use a `test-utils/` or `testing/` directory. What matters is
what the compiler sees, and here it is two guarantees:

- every edge into `testkits/` from a library is `[dev-dependencies]`, so `cargo build` for any
  product never touches it — the crate cannot end up in a release graph;
- the one exception is a *sample* (never released) and an adapter's off-by-default feature, both
  of which are stated and guarded.

The alternative — a `#[cfg(test)]` module inside a product crate — is exactly the mistake this
tier exists to prevent: every consumer that compiles the crate inherits the double. A path
spelled `tests/support/…` is the other shape, and it inverted the arrow (a package reaching into
the lane tree) instead of keeping the edge explicit.

## The rules (enforced, not conventions)

- **No package tier reaches `tests/`.** `crates/`, `backends/`, `integrations/` and `frontends/`
  may not depend on a lane; a double that crate tests need belongs here, not under `tests/`.
- **A testkit is dev-only by default.** `crates/`, `backends/` and `frontends/` may name one only
  in `[dev-dependencies]`.
- **A sample may link one.** `examples/desktop/cli` ships a `--backend fake` mode; that binary is
  never released, so linking the simulated radio is the point, not a leak.
- **An adapter may carry one only behind a non-default feature.** `tauri-plugin-bleng`'s
  `dev-fake-backend` is opt-in, so no host app inherits an in-memory radio by installing the
  plugin.
- **A testkit depends on `crates/`, `backends/in-memory` and other testkits only.** It knows the
  contract and nothing about a carrier, an app or a lane.

`tools/tests/test_layering.py` checks all of this from the declared Cargo edges (including the
`optional` flag and the default-feature list), so the rule cannot rot into prose.

## Nothing here is evidence

A testkit runs without hardware. Passing a lane that uses one proves plumbing, dispatch and
event delivery — never a real controller, peer or stack. Radio claims belong to a device lane's
receipt.
