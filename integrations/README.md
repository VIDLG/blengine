# `integrations/` — framework adapters

An adapter makes `crates/` usable from a framework. It owns the framework's idioms (commands,
channels, lifecycle hooks, language bindings) and **no BLE logic and no second protocol**.

| Adapter | Platform | Surface |
|---|---|---|
| `react-native-bleng` | iOS + Android (Nitro modules) | the RN typed API over the UniFFI image (`bleng-uniffi`) |
| `tauri-plugin-bleng` | desktop today, Tauri mobile by design | typed Tauri commands + `tauri::ipc::Channel` lanes + a `guest-js` TS package |

The previous low-level frame-tunnel plugin (`tauri-plugin-blehub`) was retired on 2026-11-28; its
design record survives in `docs/research/integrations/` and the code in git history.

## The arrow

```
integrations/ ─→ crates/ ─→ platforms/ (per backend feature)
integrations/ ✗→ examples/        examples/ ─→ crates/
```

An adapter must survive the deletion of any sample: if two consumers share code, that code belongs
in `crates/`. This is why the desktop assembly (`bleng-host`), the wire schema (`bleng-protocol`) and the
daemon policy (`bleng-server`) are crates, while `examples/desktop/*` is only a runnable sample.

## Which one to use

- **A Tauri app** → `tauri-plugin-bleng`. The plugin assembles its own owner on desktop
  (`init(Backend)`), or takes one from the app's platform code on mobile
  (`init_deferred()` + `deliver_backend`). No daemon, no socket, no token.
- **A React Native app** → `react-native-bleng`.
- **A script, an editor plugin, a headless host** → the `bleng-desktop` CLI/daemon, not an adapter.

## Adapter themes (both adapters, deliberately aligned)

- **Verbs**: `initialize`, `beginScan`, `beginConnect` + `wait` + `cancel`, `subscribe`, … so a
  project that ships both surfaces teaches one vocabulary.
- **Answers are terminals**: resolving means the BLE operation settled; acceptance of a submission
  is never a separate event a caller has to wait for.
- **Refusals are data**: a stable `code` to branch on, plus a message for humans.
- **Lanes are per call**: the Tauri adapter uses the `Channel` an invoke created; RN uses the handle
  its `begin*` returned. Neither demultiplexes one global stream.
- **UniFFI is not between an adapter and the core**: it is the *foreign-language boundary* (RN, and
  a mobile app's platform side). A Rust adapter calls Rust.
