# Apple `auto_connect`：从「拒绝」改成「接受」的决定与证据（2026-11-29）

## 结论

Apple backend 不再拒绝 `ConnectCommand.auto_connect`。拒绝本来就是错的：CoreBluetooth **没有
一次性连接**可退回到，`connect(_:options:)` 一直是「peer 可连时才完成」的挂起请求，这正好就是
`auto_connect` 契约要求的语义。改动只在 Apple backend 与四处文档/帮助文本，`crates/blehub` 的
DTO、九份快照、任何 wire 形状都没变。

## 平台事实（本地 SDK 头文件）

`.../CoreBluetooth.framework/Headers/CBCentralManagerConstants.h`：

```objc
/*!
 *  @const CBConnectPeripheralOptionEnableAutoReconnect
 *
 *  @discussion An NSNumber (Boolean) indicating that the AutoReconnect is enabled for the peripheral
 *              is connected. After peripheral device is connected, this will allow the system to
 *              initiate connect to the peer device automatically when link is dropped. Caller will
 *              get notified about the disconnection with potential delay via
 *              centralManager:didDisconnectPeripheral:timestamp:isReconnecting:error:
 */
CB_EXTERN NSString * const CBConnectPeripheralOptionEnableAutoReconnect NS_AVAILABLE(14_0, 17_0);
```

两点读法决定了实现：

1. 该选项是**链路建立之后**的扩展（"After peripheral device is connected…"），不是「第一次连上之前
   的等待」；后者本来就是 `connect` 的默认行为。
2. 它会**延迟断开回调**，并让系统在 App 背后重连 —— 这与本契约「连接 id 一旦结束就是终态」冲突
   （Android 的做法相同：`DISCONNECTED` 就 retire 路由，系统之后的 `CONNECTED` 到达时该路由已失效）。

因此：接受 `auto_connect`，**不**传 `CBConnectPeripheralOptionEnableAutoReconnect`。若将来产品要
「链路断开后自动重连」，那需要两端一起新增契约（新连接 id，或一个 `isReconnecting` 事实），不属于
本 flag。

## 改动

| 位置 | 改动 |
|---|---|
| `platforms/apple/Sources/BleHubApple/AppleBleBackend.swift` | 删除 `NotSupported("CoreBluetooth cannot request an auto-connect link")`，换成解释上述两点决定的注释；`connect` 仍以 `options: nil` 发起 |
| `crates/blehub/src/contract/commands.rs` | `ConnectCommand.auto_connect` 文档写明两端**用等待表达**、都不承诺链路结束后重连，并说明 `EnableAutoReconnect` 不被使用 |
| `crates/bleng-host/src/lib.rs` | `begin_connect` 文档同步 |
| `examples/desktop/cli/src/main.rs` | `--auto-connect` 帮助文本：Android 与 Apple 都会等待；只有开发 fake 会拒绝 |
| `testkits/blehub-testkit/src/environment.rs` | fake 仍拒绝，但理由改成自己「没有 standing-connect 模型」，不再声称模仿 macOS |

## 验证（离线，全部在当前树跑过）

| 命令 | 结果 |
|---|---|
| `pixi run just apple::test` | Swift backend 编译 + 37 tests（含 `SystemLossWitnessTests` 20 条）全过 |
| `pixi run just apple::prepare` → `desktop::apple-gate` | `verified Apple backend linkage` |
| `pixi run just test::all` | 738 passed, 1 ignored（35 suites） |
| `pixi run just desktop::test` | 84 passed, 1 ignored |
| `pixi run just lint` | clippy 无 issue、ruff 通过 |

## 真实 radio 证据（macOS + nRF52840 DK A，2026-11-29）

真机跑通了，用的就是这台 Mac 的 CoreBluetooth 与 DK A（`BleHubMultiRfV2DKA`，`fd600000`）：

```sh
pixi run just tauri::radio-fixtures          # 启动两个 DK 的多功能 fixture
.work/cargo-target/apple/debug/bleng-desktop serve --backend apple --socket /tmp/bleng-rf.sock --verbose &
.work/cargo-target/apple/debug/bleng-desktop gatt --socket /tmp/bleng-rf.sock \
    --name BleHubMultiRfV2DKA --auto-connect --scan-timeout 12
```

三件事同时成立，缺一不可：

1. **flag 真的过了 wire**（daemon 的 verbose 行，`crates/bleng-server/src/serve/dispatch.rs` 为此加上了该字段）：

   ```
   blehub: connect id=c1 connection=2 auto_connect=true
   ```

2. **Apple 接受并连上**（不再有 `not_supported`），完整 GATT 拓扑：

   ```
   peer: 7
   connection: 2
   gatt session: 3
   service 0000180a-… (primary, id 1)      # device information
   service fd600000-… (primary, id 2)      # fixture service
     characteristic fff10000-… [read write write-without-response]
     characteristic fff20000-… [read notify indicate]
     characteristic fff50000-… [read indicate]
     characteristic fff30000-… [read]
     characteristic fff40000-… [write write-without-response]
   ```

   顺带看到 `primary` 现在是必填事实（`service … (primary, id 2)`），与 §9-#7 的改动一致。

3. **拒绝路径没被顺手删掉**（负向对照：同一命令打开发 fake）：

   ```
   blehub: the daemon refused the request: connect: BLeng dispatch rejected: backend does not
   support this operation: the dev fake cannot model a standing auto-connect link
   ```

清理：`radio-fixtures-stop` 已停掉本次启动的两个 fixture，daemon 已终止，socket 已删除。

## 顺带修掉的构建缺陷（否则上面的证据拿不到）

第一次跑 `scan --backend apple` 时进程看上去「挂住」，其实是 Swift 侧静态库**过期**：

```
BleHubUniFfi/blehub.swift:8854: Fatal error: UniFFI API checksum mismatch: try cleaning and rebuilding your project
```

根因不在 UniFFI：`crates/bleng-host/build.rs` 只在 `build.rs` 或两个环境变量变化时重跑，而
**不把“暂存包目录的内容”当输入**。重新 `apple::prepare` 之后，`platforms/apple-host/.build` 里还是上一次
的 Swift 静态库（旧 bindings + 旧 checksum），Rust 侧已是新的 `blehub`，于是运行时 abort。

修法（`crates/bleng-host/build.rs`）：

```rust
println!("cargo:rerun-if-changed={}", package_path.display());
```

并删一次 `platforms/apple-host/.build` 让当前树重建。此后重新 stage 会自动让 launcher 的
Swift 一半重建，不再需要人工 `cargo clean`。

## 构建路径（顺带修的结构性缺陷）

Apple 链接产物现在落在**独立的 target 目录** `.work/cargo-target/apple/debug/bleng-desktop`。

原来 `desktop::apple-gate` 和 `desktop::test`／`test::all` 编译**同一个二进制路径**，谁后跑谁赢：
一次普通 `cargo test` 就会把带 Apple backend 的产物换成没有它的，报错只在运行时出现
（`the Apple backend is not linked into this build`）——2026-11-28 的 launchd 报告里
`last exit code = 1` 正是这个原因，今天我又踩了一次。`just/desktop/mod.just` 里现在用
`apple_target_dir` 把两者分开，代价是多一份编译缓存。

## 仍未验证

- **iOS**：本候选没有 iPhone RF（需要手机在场；本轮的 macOS 证据不能替代 iOS）。
- 链路**断开之后**的系统重连（`EnableAutoReconnect`）本契约不承诺，也没有测试——这是刻意的取舍，不是遗漏。
