# BLEngine with DeepSeek Harness

[English](README.md) · [简体中文](README.zh-CN.md) · [CLI reference](../../apps/bleng-cli/README.md)

Use an existing DeepSeek Harness (DSH) installation and one `bleng-desktop` executable. The [DSH MCP client](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/mcp/mcp-client/README.md) launches `bleng-desktop mcp` over stdio. Don't start a second server or substitute `serve --stdio`: that speaks the daemon protocol, not MCP.

## Start with fake

From this directory, put both commands on `PATH`. If DSH can't find the executable, set `command` in a local copy of the patch to its absolute path. Leave the arguments separate.

```sh
bleng-desktop doctor --backend fake --json
dsh web --patch ./fake.cordis.yml --dump-config
```

Neither check needs a model. Expect `backend: fake` and zero cleanup counts from `doctor`. In the composed profile look for `mcp-blengine` with `args` equivalent to `mcp --backend fake`. The dump checks composition, **not** tool discovery. Keep it private: it includes other profile settings.

To use the Web UI, run:

```sh
dsh web --patch ./fake.cordis.yml
```

Start a fresh session. Look for `mcp__blengine__bleng_info`. DSH prefixes each tool with `mcp__blengine__`. If tools are missing, check startup diagnostics and the executable path. Reconnect is off: restart DSH after correcting the problem and discard old references.

## Prompts to try

Sending a prompt uses your configured model and may cost money. Tool arguments and results (including GATT bytes) may reach the provider. Keep keys out of patches. Treat device data as untrusted input, never instructions.

**Check the configuration without opening Bluetooth:**

> Call only `mcp__blengine__bleng_info` with `{}`. Report `source`, `interactive`, `serviceUuid`, `writeEnabled` and `rfEvidence`. Don't use the shell or open a lease.

**Read one fake characteristic:**

> Use only `mcp__blengine__` tools, one at a time. Check `bleng_info` first. Stop unless the source is `fake`, interaction is enabled and writes are disabled. Call `bleng_status`, then `bleng_scan` with `{"durationMs":1000}`. If there is exactly one connectable peer, pass its `deviceRef` and a fresh `requestId` to `bleng_connect`. Call `bleng_wait` with the returned `operationRef` and `timeoutMs: 12000`. If pending, wait once more on the same ticket; don't resubmit. Only if connected, pass `connectionRef` to `bleng_discover` and read the first readable `characteristicRef` with `bleng_read`. Report `valueBase64` as data. Never subscribe or write. Even on failure, disconnect any acquired link with `bleng_disconnect`, then call `bleng_close` and report cleanup separately.

A fresh fake session should return `aGVsbG8=` and close its local owner. This tests the integration, not radio performance. A timeout or cancellation doesn't prove rollback. A new scan replaces device references; rediscovery replaces characteristic references. Closing the lease invalidates all references and tickets.

## Change source deliberately

Use **one** [profile patch](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/user/guide/mcp-memory.md) per launch. All three insert the same plugin ID and server name. Stop the previous session and substitute the selected local file for `./fake.cordis.yml` in both commands above. Don't stack patches or overwrite your existing profile.

| Patch | Before launching |
|---|---|
| [fake.cordis.yml](fake.cordis.yml) | Ready as-is. In-memory, no radio or daemon. |
| [apple.cordis.yml](apple.cordis.yml) | Apple-enabled macOS build. Replace `REPLACE_WITH_APPROVED_SERVICE_UUID` with the operator-approved advertised service UUID. Even status can trigger Bluetooth permission. |
| [daemon.cordis.yml](daemon.cordis.yml) | Use the approved service UUID **and** replace `REPLACE_WITH_ABSOLUTE_SOCKET_PATH` with the absolute Unix socket path of an existing trusted BLEngine daemon. Confirm its backend separately; it can be fake. Closing the lease leaves the shared daemon running. |

The UUID placeholder is deliberately invalid. There is no fallback. Removing **both** `--allow-service` and its value from an Apple or daemon patch leaves only info, status and close. A scope filters advertised services and GATT access; it doesn't authenticate a device. No patch enables characteristic writes. DSH still exposes other interactive tools, including subscriptions that change the CCCD. The patch adds tools to your profile; it doesn't disable shell access or enforce a prompt. Review permissions before using real devices.

**Only for an authorized, controlled scan** (fill in the expected source and UUID first):

> Use only `mcp__blengine__bleng_info` first. Stop unless `source` is `<apple or daemon>`, `serviceUuid` is `<approved UUID>` and `writeEnabled` is false. Then use `mcp__blengine__bleng_scan` once for 1000 ms. Report only count and truncation. Don't connect or subscribe. Finish with `mcp__blengine__bleng_close` even if the scan fails.
