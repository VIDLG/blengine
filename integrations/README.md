# `integrations/` — framework adapters

An adapter makes `crates/` usable from a framework. It owns the framework's idioms (commands,
channels, lifecycle hooks, language bindings) and **no BLE logic and no second protocol**.

| Adapter | Platform | Surface |
|---|---|---|
| `react-native-bleng` | iOS + Android (ubrn JSI) | the RN typed API over the UniFFI image (`bleng-ffi`) |
| `tauri-plugin-bleng` | macOS, iOS, and Android | typed Tauri commands + pull lanes + a `guest-js` TS package (`@blengine/tauri-bleng`) |

The previous low-level frame-tunnel plugin (`tauri-plugin-blehub`) was retired on 2026-11-28; its
design record survives in `docs/research/integrations/` and the code in git history.

## The arrow

```text
integrations/ ─→ crates/ ─→ backends/ (per backend feature)
integrations/ ✗→ examples/        examples/ ─→ crates/
tauri-plugin-bleng ✗→ bleng-wire / bleng-server
```

An adapter must survive the deletion of any sample: if two consumers share code, that code belongs
in `crates/`. This is why the engine and provider assembly (`bleng`), the daemon wire schema
(`bleng-wire`) and the daemon policy (`bleng-server`) are crates, while `examples/desktop/*` is
only a runnable sample. `tauri-plugin-bleng` depends on `bleng` and `bleng-core`
(`@blengine/bleng-core`), never on the daemon's `bleng-wire` or `bleng-server`.

## Which one to use

- **A Tauri app** → `tauri-plugin-bleng`. Pass the `BackendChoice` to `init(choice)`; on Android that
  is `BackendChoice::Android`, and the same in-process setup registers the platform half first.
- **A React Native app** → `react-native-bleng`.
- **A script, an editor plugin, a headless host** → the `bleng-desktop` CLI/daemon, not an adapter.

## Adapter themes (both adapters, deliberately aligned)

- **Verbs**: `initialize`, `beginScan`, `beginConnect` + `wait` + `cancel`, `beginSubscription`, … so a
  project that ships both surfaces teaches one vocabulary.
- **Answers are terminals**: resolving means the BLE operation settled; acceptance of a submission
  is never a separate event a caller has to wait for.
- **Refusals are data**: a stable `code` to branch on, plus a message for humans.
- **Lanes are per call**: both adapters return per-call bounded pull cursors (`nextEvent`). Neither
  demultiplexes one global stream.
- **UniFFI is not between an adapter and the core**: it is the *foreign-language boundary*
  consumed by React Native (`ubrn` JSI bridge over `bleng-ffi`). A Rust adapter calls Rust (`bleng`)
  directly.
