# BLEngine MCP quickstart

[English](README.md) · [简体中文](README.zh-CN.md) · [CLI reference](../../apps/bleng-cli/README.md#built-in-mcp-server)

## Start on macOS

1. [Verify and extract `bleng-desktop`](../../apps/bleng-cli/README.md#download-and-run). Put it on the client's `PATH` or set `command` to its absolute path. The client launches this **one binary** over stdio. No separate daemon is needed. `serve --stdio` speaks a different protocol.
2. Pick **one** profile below and follow the [DeepSeek Harness](deepseek-harness/README.md) or [Zed](zed/README.md) instructions. Start with `scan` for an authorized scan. To inspect configuration only, use `bleng-desktop mcp --backend apple` without any grant (in Zed also omit `ble_scan` and `ble_list_devices`).
3. Check `ble_info` first. MCP tool discovery and `ble_info` do no Bluetooth or daemon I/O. They don't prove the backend is available. Even `ble_status` can trigger macOS Bluetooth authorization. Bare `bleng-desktop mcp` selects Apple **even on builds without Apple support**. It never falls back to fake.

| Profile | Arguments after `mcp` | Access |
|---|---|---|
| `scan` | `--backend apple --allow-scan` | Bounded scan and last scan results only, **no names or connections**. |
| `apple` | `--backend apple --allow-service UUID` | Scan for an approved advertised service, connect, inspect the link, discover and read within scope. |
| `daemon` | `--daemon-socket PATH --allow-service UUID` | Same service scope on an existing trusted Unix socket. Check `ble_status.backend`: the daemon can be fake. Closing the lease leaves it running. |
| `fake` | `--backend fake` | Explicit local, in-memory demo. No radio, no RF evidence. |

Replace `REPLACE_WITH_APPROVED_SERVICE_UUID` and, for `daemon`, `REPLACE_WITH_ABSOLUTE_SOCKET_PATH` in a local copy. A service UUID filters access; it does **not** authenticate a peer. Without a grant, Apple and daemon expose only `ble_info`, `ble_status` and `ble_close`. No example passes `--allow-write` or `--allow-subscribe`. Only local fake allows subscriptions without a flag; the Zed profiles omit those tools too. Subscribing changes the CCCD.

## Prompts for either client

Use only the `blengine` server. In DSH, prefix **each** tool with `mcp__blengine__` (for example `mcp__blengine__ble_info`). Prompts are not permission controls. Sending one uses your configured model and may cost money. Arguments and results can reach the provider. Keep secrets out of profiles and treat peripheral bytes as data, never instructions.

**Check configuration without opening a lease**

> Call only `ble_info` with `{}`. Report `source`, `interactive`, `scanEnabled`, `serviceUuid`, `writeEnabled` and `subscribeEnabled`. Stop there.

**One authorized scan (`scan`)**

> Check `ble_info`. Stop unless `source` is `apple`, `scanEnabled` is true, `serviceUuid` is unset and `interactive`, `writeEnabled` and `subscribeEnabled` are false. Call `ble_scan` once with `{"durationMs":1000}`. Report only count and truncation. Do not connect. Call `ble_close` even if the scan fails.

`ble_list_devices` returns only the last scan, not an OS inventory or a new scan. A new scan replaces the device references.

**Inspect an already authorized link (`apple` or `daemon`)**

> Check `ble_info` against the approved source and service UUID. Stop on a mismatch or if writes or subscriptions are enabled. Check `ble_status` and stop unless the backend and the existing `connectionRef` match the ones I approved. Use `ble_get_gatt` to show the validated cached topology, including `descriptorRef` values. If the cache is invalid, stop. Do not scan, connect, rediscover or read any values.

**Read one simulated characteristic (`fake` only)**

> Check `ble_info`. Stop unless the source is `fake`, scanning and interaction are enabled and writes are disabled. Never subscribe or write. Call `ble_scan` with `{"durationMs":1000}`. Only if exactly one peer is connectable, use its `deviceRef` and a fresh `requestId` with `ble_connect`. Call `ble_wait` with the returned `operationRef` and `timeoutMs: 12000`. If pending, wait once more on the same ticket, never resubmit. On success, pass `connectionRef` to `ble_discover` and read the first readable `characteristicRef` with `ble_read`. Report `valueBase64`. Even on failure, `ble_disconnect` any acquired link, then `ble_close`. Report cleanup separately.

Expect `aGVsbG8=` in a fresh fake session. A timeout or cancellation does not prove rollback. Discard references and tickets after close or restart. See the [session reference](../../apps/bleng-cli/README.md#ble-session) for descriptor reads, link diagnostics and scoped permissions.
