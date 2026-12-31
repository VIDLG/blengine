# BLEngine with Zed Agent

[English](README.md) · [简体中文](README.zh-CN.md) · [CLI reference](../../apps/bleng-cli/README.md)

Each JSON file pairs a local [MCP server](https://zed.dev/docs/ai/mcp) with a named [Zed Agent profile](https://zed.dev/docs/ai/agent-profiles). Zed launches the single `bleng-desktop` executable with `mcp` over stdio. No extension, wrapper or separate server is needed. `serve --stdio` is a different protocol.

## Try the fake profile

1. Check the executable without a model or radio:

   ```sh
   bleng-desktop doctor --backend fake --json
   ```

   Expect `backend` to be `fake` and all `cleanup` counts to be zero. If Zed doesn't inherit your terminal's `PATH`, use the absolute executable path as `command`, keeping `args` separate.
2. Run `zed: open settings file` from the Command Palette. Merge [fake.settings.json](fake.settings.json) into **user** settings. For empty settings use the whole object. Otherwise add just `context_servers.blengine` and `agent.profiles.blengine` inside the existing maps. Preserve other entries; don't create duplicate keys.
3. Open **Settings → AI → MCP Servers**. Check that `blengine` is green (Server is active). This checks the server connection, not a BLE operation. If it fails, check the tooltip, executable path and `bleng-desktop mcp --help`.
4. In a new native Zed Agent thread, select **BLEngine · Fake GATT**. Use `agent: manage profiles` to check the tool list. The profile enables only the listed BLEngine tools, no terminal or file tools. Keep [tool permissions](https://zed.dev/docs/ai/tool-permissions) on confirmation and review any overrides. Tool availability and approval are separate.

The server entry isn't private to this profile. Other profiles can enable all servers, and Zed can forward MCP servers to external agents. These profiles don't constrain external agents or terminal threads. Remove both entries when done or switch back to fake.

## Prompts to try

Sending prompts uses your configured model. Tool arguments and results, including GATT values, may reach the provider and incur charges. Don't put credentials in settings or treat peripheral bytes as instructions.

**Inspect without opening Bluetooth:**

> Use only the `blengine` server. Call `bleng_info` with `{}` and report `source`, `interactive`, `serviceUuid`, `writeEnabled` and `rfEvidence`. Stop there.

**Read one fake characteristic:**

> Use only `blengine` tools, one at a time. First call `bleng_info`; stop unless `source` is `fake`, `interactive` is true and `writeEnabled` is false. Call `bleng_status`, then `bleng_scan` with `{"durationMs":1000}`. If there's exactly one connectable peer, call `bleng_connect` with its `deviceRef` and a fresh `requestId`. Pass the returned `operationRef` to `bleng_wait` with `timeoutMs: 12000`. If pending, wait once more on the same ticket, never resubmit. Only if connected, call `bleng_discover` with `connectionRef`, then `bleng_read` with the first readable `characteristicRef`. Report `valueBase64` as data. Even on failure, call `bleng_disconnect` for any acquired link, then `bleng_close`. Report cleanup separately.

Expect `aGVsbG8=` from a fresh fake session and `leaseClosed: true` on close. Fake is never RF evidence. A timeout or cancellation doesn't prove rollback. A new scan replaces device references; rediscovery replaces characteristic references. Never reuse references or tickets after close or restart.

## Switch to a scoped scan

Use a local copy of **one** overlay below. Replace `REPLACE_WITH_APPROVED_SERVICE_UUID` with the operator-approved advertised service UUID. The placeholder is deliberately invalid. A service filter is not device authentication. Use only in a controlled environment with authorization.

| Overlay | Profile | Requirements |
|---|---|---|
| [apple.settings.json](apple.settings.json) | BLEngine · Apple scan | Apple-enabled macOS build. Even `bleng_status` may trigger Bluetooth authorization. |
| [daemon.settings.json](daemon.settings.json) | BLEngine · Daemon scan | Replace `REPLACE_WITH_ABSOLUTE_SOCKET_PATH` with an existing trusted BLEngine daemon's absolute Unix socket path. Verify its backend separately: it can be fake. Closing this lease does not stop the shared daemon. |

Close the old lease. **Replace both `blengine` entries**, not just `args`, and don't merge tool lists. Check the server again and select the matching profile in a new thread. Both scan profiles expose only info, status, scan and close to Zed Agent. The scoped server itself permits more, including subscriptions that change the CCCD. No overlay grants characteristic writes. To restrict the server to info, status and close, remove `--allow-service` and its value from the Apple or daemon arguments and remove `bleng_scan` from the profile. There's no automatic fallback.

**Authorized scan only** (fill in the expected source and UUID):

> On `blengine`, call `bleng_info` first. Stop unless `source` is `<apple or daemon>`, `serviceUuid` is `<approved UUID>` and `writeEnabled` is false. Call `bleng_scan` once with `{"durationMs":1000}`. Report only count and truncation. Finish with `bleng_close` even if the scan fails.
