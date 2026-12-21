# BLEngine 测试外设

[English](README.md) · [简体中文](README.zh-CN.md) · [夹具职责划分](../../docs/research/peripheral/peripheral-provider-ownership.zh-CN.md)

当前 RF 测试使用 [nRF52840 Multifunction Fault v2 夹具](nrf52840/README.zh-CN.md)。Mac 协调实体 DK 与运行 React Native、Flutter 或 Tauri 的 Android 手机和 iPhone，也支持 macOS CoreBluetooth Central。夹具仅用于测试，BLEngine 不对外提供 Peripheral API。

## 目录内容

- `pixi.toml` 和 `pixi.lock` 固定 `tests/peripherals/wheels/<sha256>/` 下受审的测试专用 `nrfix` wheel。单独检出 BLEngine 即可，无需相邻仓库或调整 `sys.path`。
- [Profiles](nrf52840/firmware/profiles/) 和 [contracts](nrf52840/firmware/contracts/) 保存冻结的 A/B 输入。每次实机会话都要重新核验已装镜像。
- BLEngine 的 [DirectFixture 子类](nrf52840/direct_fixture.py)负责场景文件交接。BLEngine 协调测试宿主并核验 [RF 证据](../../tools/rf/evidence.py)。[回归测试](nrf52840/tests/)无需硬件。通用 BTP/故障仿真器与合成夹具资源已迁至 `nrfix.testing`，本地[辅助目录](nrf52840/support/)仅保留 BLEngine 场景辅助。

`nrfix`（`src/nrfix/`、`firmware/`、`profiles/`）是纯 Python 直连 BTP 驱动、协议编解码、原生物理锁、A/B 声明和已装镜像身份绑定的唯一来源（AutoPTS 与 `socat` 已退役）。禁止在已租用的 DK 上另开传输通道。

每次运行 `python -m tools.rf` 或 `python -m tools.rf.evidence` 都用新进程。[`rf_runtime()`](../../tools/fixture_runtime.py) 在导入 SDK 前拒绝已加载 `nrfix` 或 `nrftest` 的进程，并按 wheel 核对安装版本、文件清单及每个文件的内容（含内置资源）。整条命令使用独立的临时字节码缓存，覆盖故障复验时的延迟导入。仅用 `-B` 仍会读取旧缓存。若中途更换固定的 wheel，后续 `runtime_identity()` 校验会失败。

## 离线候选回放

[`tools.rf.candidate_replay`](../../tools/rf/candidate_replay.py) 接收已审核的 `nrfix` 宿主目录和独立保存的 `manifest.json` SHA-256。冻结包包含可执行代码，只在兼容平台上运行来源可信的包。调用时显式选择槽位和协议。

```sh
pixi run python -m tools.rf.candidate_replay /path/to/frozen-host --pin HOST_PIN --slot a --protocol candidate
```

验证器在启动私有副本前核对固定 SDK、包内两份 Profile、选中槽位和所有输入。报告格式由已审核的清单决定。没有 `schema_version` 的历史包只允许 v1，后续包明确声明 `schema_version` 为 2 至 8。报告不能自行改变验证要求。

- `candidate` 复验四种模拟 ATT 拒绝的票据、终态摘要和会话清理。格式 2 还核对两次 HELLO 实读的镜像与 Profile、同一连接上两次挂起读的放行和九次属性更新。逐次比较句柄、数据库代次、ATT 字节及读回值，覆盖关闭 CCC 后的静默和指示的独立确认。
- 格式 3 增加独立的 `persistence` 运行。按固定槽位核对广播和扫描响应字节，逐轮检查十次重连后的属性保留、订阅清零、恢复计数、代次和 ATT 读取，再验证最后一次恢复和被动关闭。
- 格式 4 增加独立模拟连接的 `service_changed`。增删测试服务时逐项核对 Service Changed 指示和确认、服务发现结果、旧句柄失效、三个 CCC 的值和原始挑战值读回。真实 Android 探针仍需独立验证缓存失效与重新发现。
- 格式 5 复用格式 4 的场景，要求固定的 `nrfix` wheel 及 `nrfix` 版本键。格式 1 至 4 使用原始摘要对应的 `nrftest` wheel。两包的版本号都为 `0.2.0`，不能互换。
- 格式 6 增加 `notification_tx`，并固定 `candidate_wire.py` 解码器。验证器检查 12 次更新中的最近 8 条、通知原始字节、4 条淘汰记录、10 次控制器完成和其中一次延迟完成。未观察到的 Zephyr TX 回调计数必须为零。控制器计数不能单独证明应用收包。
- 格式 7 增加 `gatt_reset`。模拟器在一次常驻会话中连续十轮修改属性表、断连、显式清空并恢复冻结的 Profile。验证器逐轮核对连接与数据库代次、9 项和 23 项的属性数量、广播状态与复播计数，最后核对关闭结果。初值基准从固定 Profile 推导，同时核对三个 CCC 归零、只写值拒绝读取、临时服务句柄失效。
- 格式 8 固定负责串口与启动检查的 `dk_access.py`。离线 `candidate` 在模拟器上执行空闲核验，`idle_probe` 记录代次、模式和四个能力字节。`zephyr-v2` 回放的 `idle_probe` 为 `null`。离线回放不会打开 USB。
- 按协商的 GAP 字节解释 16 字节控制所有者标识。GAP `5`、`7` 原样使用输入身份。GAP `15`、`31` 必须调用 `open_fresh()`，前四字节为开启代次的小端编码，后十二字节不能全零。Apple 交接文件仍使用场景 UUID。首次广播核对前缀，常驻重连沿用原所有者。GAP `7`、`15`、`31` 支持常驻广播。GAP `31` 增加 `END_LINK`，用于由夹具结束一条已核对的连接。
- `zephyr-v2` 使用包内 SDK 模拟器并确认候选拒绝旧协议查询。该版本包含的发布、重连、Service Changed、通知历史和 GATT 清空恢复字段均为 `null`。

`nrfix-offline-replay` 输出只描述本地模拟。安装身份、实机 RF、Central 取消和应用接收仍需独立证据。该入口无需安装额外 wheel，现行 RF 路径保持原样。

## Apple 实板对照

[`tools.rf.candidate_apple`](../../tools/rf/candidate_apple.py) 在已授权且装好固件的 DK 上运行一项 macOS RF 场景。它会打开配置指定的串口、启播并操作 GATT 服务，不刷写、不复位、不自动尝试其他协议。Rust 镜像选择 `candidate`，参考镜像选择 `zephyr-v2`。两次运行使用同一槽位、受审的格式 8 冻结宿主包及独立清单摘要、Profile 和 Apple 测试构建。`rf_runtime()` 将 SDK 与固定 wheel 核对。两条路径都从核验后的私有副本加载 DK 适配器，仅 Rust 路径加载候选客户端。每次运行使用全新的私有 `.work/` 目录保存原始日志和设备绑定。

```sh
pixi run python -B -m tools.rf.candidate_apple /path/to/frozen-host --pin HOST_PIN --slot a --protocol candidate --scene gatt --output .work/comparison/rust-gatt
```

- `gatt` 检查读取、带响应写入、读回、通知和指示的独立回执，以及读、写、开启和关闭 CCC 各自的 ATT `0x0e`。四条故障回执会占用候选板的槽位 60 秒。收到忙回复时本次运行失败，请等保留期结束再启动下一项故障场景。
- `cancellation` 挂起真实读取，取消排队的第二次读取，放行第一条并再次读取。两组场景都要求断连后固件复播一次，Central 释放资源，夹具被动关闭。每次按当前安装的固件选择协议和新目录。切换固件由 `nrfix` 单独授权执行。

独立保存每次成功运行的 `passed.json` SHA-256。完成匹配的 `zephyr-v2` 运行后，离线比较两份本地回执。比较器核对关联日志、交接标记、关闭、同一物理身份、各自独立的会话与启动、宿主清单、Apple 程序、Profile 及操作事实。它不会重放真实无线通信。只有最后的汇总省略了本机设备标识。

```sh
pixi run python -B -m tools.rf.candidate_compare --candidate .work/comparison/rust-gatt RUST_PASS_PIN --reference .work/comparison/zephyr-gatt ZEPHYR_PASS_PIN --host-manifest /path/to/frozen-host/manifest.json
```

### 使用 Rust CLI 的受管场景

A 板已安装 Rust 镜像且获得测试授权时，给 `scene` 或 `sequence` 传入 `--fixture-backend native`。后端参数现在是必填的；评审参考路径才使用 `zephyr-v2`，不能依赖隐式默认。两套输入不能混用。准备已核验的 CLI、SWD 程序、对应的构建与冻结宿主、新鲜空闲快照，以及由 [`nrfix dk bind`](../../../nrfix/crates/nrfix/README.md#原生-dk-交付) 生成的本机私有 `rust-idle-v1` 绑定。绑定只证明本次物理 DK 和启动，不是 Apple RF 参考；历史证据如果验证器明确要求，仍可使用 Python `candidate_apple` 绑定。Rust CLI 独占现场 DK 通道。该入口不刷写或复位。

```sh
pixi run python -B -m tools.rf sequence --surface flutter --platform ios \
  --fixture-backend native --tier full --device DEVICE --app APP --app-tree-sha256 APP_PIN \
  --dk-a-identity DK_A_ID --native CLI CLI_PIN --frozen-host HOST HOST_PIN \
  --image BUILD MANIFEST_PIN --snapshot IDLE_PIN --worker WORKER WORKER_PIN \
  --binding-kind rust-idle-v1 --binding PRIVATE_BINDING BINDING_PIN --output NEW_ROOT \
  --authorize-install --authorize-fixture-start --authorize-verify-flash
```

日常开发反馈可将 `--tier full` 换为 `--tier quick`；它只执行 `io`、`disconnect` 和 `write-reject`，不能算门禁。单场景将 `sequence` 和 tier 换为 `scene` 和 `--scene io`。Android 平台及 App 参数换为 `--platform android --apk APK --apk-sha256 APK_PIN --authorize-bluetooth-permissions --use-root`。iOS 的 `--release-before-install` 仅限获准释放的开发测试宿主。整批运行期间不得另开通道。核验失败后先实读 DK 状态，再用新目录执行。

```sh
pixi run python -B -m tools.rf.verify_native_mobile NEW_ROOT --managed --pin INDEX_SHA256 \
  --source HOST --binary CLI --image BUILD --binding-kind rust-idle-v1 \
  --binding PRIVATE_BINDING BINDING_PIN
```

签名 App、会话、各场景清单与回读文件一同保存。`NEW_ROOT.private` 可能含原始凭据，仅在本机保留。单个子包或独立探针不能证明受管会话释放。[提速报告](../../docs/testing/reports/2026-12/2026-12-20-managed-speed.md)记录了六宿主 quick 和 full 实测；[全矩阵复验](../../docs/testing/reports/2026-12/2026-12-20-managed-speed.md)按实板顺序核对六份独立固定的 `index.json`。

### 使用 Rust CLI 的移动端探针

[原生移动端探针](../../tools/rf/native_mobile.py)在 DK A 上每次执行一个场景。支持的场景见[移动端指南](../../docs/testing/mobile-scene-lanes.zh-CN.md#6-独立移动端-rf-探针)。`--surface` 可选 `rn`、`flutter` 或 `tauri`。使用常规候选镜像、匹配的冻结宿主、独立核验的 CLI、固定 App 和当前空闲快照。Rust CLI 持有 DK 物理锁和串口。BLEngine 管理手机，复验 App 回执及原生票据或发布终态。协调器仍在独立环境使用已审核的 Python 包。

```sh
pixi run python -B -m tools.rf probe --probe native --surface flutter --platform ios --scene notification --device DEVICE --app APP --app-tree-sha256 APP_PIN --dk-a-identity IDENTITY --native CLI CLI_PIN --frozen-host HOST HOST_PIN --image BUILD BUILD_PIN --snapshot IDLE_PIN --authorize-install --authorize-fixture-start --output NEW_DIR
pixi run python -B -m tools.rf.verify_native_mobile NEW_DIR --pin MANIFEST_PIN --source HOST --image BUILD --binary CLI --binding PYTHON_RUN PYTHON_PIN --swd BEFORE BEFORE_PIN AFTER AFTER_PIN WORKER_PIN
```

Android 将 `--platform ios --app APP --app-tree-sha256 APP_PIN` 换成 `--platform android --apk APK --apk-sha256 APK_PIN --authorize-bluetooth-permissions --use-root`。iOS 仅在获准终止目标安装目录中已确认的开发测试宿主时使用 `--release-before-install`。每次都重新取得手机租约。使用支持当前身份握手的 App，保持未知 App 的运行状态。

独立固定 `manifest.json` 的摘要。现场通过后仍需离线复验，核对同一次启动的冻结 Python 参考会话和紧邻操作前后的完整 SWD 回读。完整输出仅在原机私有保存。[第一版矩阵](../../docs/testing/reports/2026-12/2026-12-18-native-mobile.md)覆盖 18 项探针。[第二版矩阵](../../docs/testing/reports/2026-12/2026-12-19-native-mobile-rejections.md)沿用六份 App 制品，连续核对 36 项探针。[读写、广播与重连报告](../../docs/testing/reports/2026-12/2026-12-19-native-mobile-reconnect.md)记录了 66、78 和 96 项矩阵。[候选 19 的矩阵](../../docs/testing/reports/2026-12/2026-12-19-native-mobile-recovery.md)增加外设主动断链。独立探针的 `host_gate_status` 保持 `pending`。

扫描与停播使用有现场凭据的 10 秒广播窗口。`cancel-connect`、`auto-connect` 和 `inventory-adopt` 先核验原所有者退役和空闲快照未变，再启动第二个 CLI 所有者，分别预期零次、一次和两次实际连接。每次选用新输出路径，同级 `NEW_DIR.private` 下的原始凭据仅在本机保存。场景结束后再进行独立回读。窗口活动期间禁止重复打开同一端点。

`recovery` 和 `recovery-ten` 需要支持 `end-link` 的 CLI 及 GAP `31` 的固件。全程保留同一 App 会话。每次读取后，`drop` 交接只授权结束当前连接代次。下一次 `resume` 必须使用上一轮成功关闭时核对过的空闲快照。每轮都要观察到 App 未请求的断连。交接失败时停止，禁止重复使用原通知授权断链。

CLI 在 App 提交请求前预设拒绝决定。协调器等 App 发出交接信号、夹具确认捕获匹配票据后，只发送一次 `release`。写入被拒绝时先核对旧值未变，再由 App 独立写入并复读新值。启用 CCC 被拒绝后，重新订阅必须成功且收到匹配的通知。停用被拒绝时，外设 CCC 保持启用。只有 App 实收第二条通知，复验结果 `after_rejected_disable` 才是 `delivered`。`unverified` 分支要求观察失败、计数不变且最终停用成功。两个分支都按实际回执判定。

### 两块原生 DK

只做短时无对端预检时，使用 [Rust DK 就绪检查](nrf52840/README.zh-CN.md#rust-dk-就绪检查)，准备好独立 CLI 和两份封存镜像即可。下方移动探针还需固定测试 SDK、冻结宿主和 App 证据。

沿用上面的原生 CLI 与 A 槽参数，选择 `--probe native-pair` 或 `--probe native-overlap`，去掉 `--scene`。传入两块板的规范身份，并同时提供三项 B 槽输入。

```sh
--dk-b-identity DK_B_ID --b-frozen-host HOST_B HOST_B_PIN --b-image BUILD_B BUILD_B_PIN --b-snapshot B_IDLE_SHA256
```

先核对两块板的实际镜像。各自使用独立审核的 Profile、镜像、冻结宿主和新鲜空闲快照。两槽共用源码快照、工具链输入与 CLI。每个 CLI 进程独占一份物理租约和一条 UART。`native-overlap` 在 B 收到一次 `HELD` 事件，等 App 完成 A 的读取后才放行 B 的同一票据。交接缺失或结果不确定时停止，复核两块板后再运行。

单次复验增加 `--b-source HOST_B --b-image BUILD_B --b-binding PYTHON_RUN_B PIN_B --b-swd BEFORE_B PIN_B0 AFTER_B PIN_B1 WORKER_PIN`。[完整双板矩阵](../../docs/testing/reports/2026-12/2026-12-20-native-mobile-dual-rust.md)使用含两组边界的 `--index`，省略两组 `--swd` 参数。每块板各需一份同启动参考。新 v3 运行要求 `close_context_verified=true`。v2 仅用于明确指定的历史矩阵回放。关闭失败时保留未决阶段及各板已有的证据。原始回执仅在本机保存。

### 混合双板探针

沿用上面的原生探针参数，改用 `--probe native-pair` 或 `--probe native-overlap`。去掉 `--scene`，增加 `--dk-b-identity` 指定 Zephyr 参考板的规范身份。两块板必须独立。A 使用固定的 CLI 和 Rust 镜像，B 使用已审核的 wheel 和 Zephyr v2。先确认两个串口空闲，每次尝试使用新证据目录。RN 和 Flutter 的 App 要支持当前 `dualProbe` 目标参数，Tauri 使用 Dashboard 计划。探针不切换固件或撤销权限。

`native-pair` 检查 A 断开后 B 仍可读取。`native-overlap` 在 A 读取前后核对 B 的同一张挂起票据，然后才允许 B 完成。交接失败或结果不明时终止本次尝试，保留证据，分别检查两块板并等待未结束的租期届满。CLI 退出后仍需实读板端空闲状态。

用 A 的同启动绑定和相邻两份回读执行常规 `--swd` 复验。[混合双板矩阵](../../docs/testing/reports/2026-12/2026-12-19-native-mobile-dual.md)还核对 B 的启动、原始读取票据、被动关闭、会话唯一性和六个宿主之间的物理身份连续性。原始回执和身份信息仅在本机保存。

### 原生矩阵与 Zephyr 的对照

固定同一块 DK A、手机、App 制品和 Profile。每个宿主用 Zephyr 运行一次完整受管序列，将 `session/` 和 18 个场景目录一同保存在 `REFERENCE/<surface>-<platform>/`。用 `pixi run python -B -m tools.rf.verify_native_mobile --zephyr REFERENCE` 清点六个宿主，评审后独立记录指纹。这个命令只清点文件。

执行[第六版矩阵复验](../../docs/testing/reports/2026-12/2026-12-19-native-mobile-recovery.md)时追加 `--zephyr REFERENCE FINGERPRINT`。[比较器](../../tools/rf/mobile_compare.py)分别复验两套回执，逐项核对写入上限、故障决定和停用被拒绝后的实际投递等观察。存在差异时返回非零退出码。独立探针的宿主验收状态保持 `pending`。

### 同一次 DK 启动下对照原生与 Python 宿主

对已授权且已安装 Rust 候选的 DK，先按上文执行 `candidate_apple --protocol candidate`，再对同一槽位、同一次启动运行 [native_apple](../../tools/rf/native_apple.py)。故障场景结束后至少留出完整的 60 秒回执保留期。每次运行使用新的私有目录。准备受审的原生程序、DK 构建清单、格式 8 宿主包副本和各自独立的 SHA-256。原生进程独占 DK 租约和 UART。BLEngine 运行同一份 Apple 测试程序并协调应用侧交接。

```sh
pixi run python -B -m tools.rf.native_apple HOST_DIR --pin HOST_PIN --slot a --scene gatt --native NATIVE_BIN NATIVE_PIN --candidate-manifest DK_MANIFEST DK_PIN --output .work/comparison/native-gatt
pixi run python -B -m tools.rf.native_compare --native .work/comparison/native-gatt NATIVE_PASS_PIN --python .work/comparison/rust-gatt PYTHON_PASS_PIN --source HOST_DIR --binary NATIVE_BIN --manifest DK_MANIFEST --central APPLE_TEST_BIN
```

验证 `cancellation` 时同时变更两侧的场景和证据目录。取消场景保留 `rf_timeout` 可执行文件，GATT 场景保留 `rf_gatt`。[离线检查器](../../tools/rf/native_compare.py)将可执行文件作为数据读取，核对两份有独立摘要的 `passed.json`，通过 Python 私有记录重算原生连接绑定。它核对独立会话、交接、终态、发布证据和被动关闭。原生回执使用 v2 格式。旧回执缺少所需绑定。原始证据仅在本地保留。详见[实板对照报告](../../docs/testing/reports/2026-12/2026-12-18-apple-native-gatt.md)。

### macOS 候选批次测试

在已授权且装有 Rust 候选镜像的 DK 上使用 [candidate_stream](../../tools/rf/candidate_stream.py)。传入与已装镜像匹配的格式 8 冻结宿主、独立保存的清单摘要和全新的证据目录。入口核对固定 SDK 和 Profile，获得指定 DK 的租约，随后启动 Rust Apple GATT 测试。整个过程不刷写、不复位。

```sh
pixi run python -B -m tools.rf.candidate_stream run /path/to/frozen-host --pin HOST_PIN --slot a --mode notification --size 100 --batches 10 --output .work/streams/notifications
```

`notification` 和 `indication` 分别逐条验证通知和指示。`read-first` 和 `publish-first` 还会读取独立的只读特征，控制请求发起顺序并记录实际回调先后。每次运行 1–10 批，每批 1–100 条，分别使用独立连接、订阅和会话。20 字节负载包含会话 UUID 和跨批序号。每条都要核对对应发布回执，以及通知的 HCI 完成记录或指示的确认终态。退订后检查仅存储更新和 300 ms 静默窗口。失败立即停止并保留部分证据。收到 `FailedAfterStore` 或 `Unknown` 终态时，在清理前保存到 `failed-publication.json`。复查后再开新一轮。实测见 [A 板报告](../../docs/testing/reports/2026-12/2026-12-17-apple-candidate-stream.md)。

独立保存输出的 `passed.json` SHA-256。使用同一份宿主清单离线复验整次运行。复验只读取本地文件。`binding.json`、`host.log` 和其他原始证据仅在本机保留。

```sh
pixi run python -B -m tools.rf.candidate_stream verify .work/streams/notifications --pin PASS_PIN --host-manifest /path/to/frozen-host/manifest.json
```

### PyO3 候选的 Apple 场景

[PyO3 联测入口](../../tools/rf/pyo3_apple.py)核对候选 wheel 的独立摘要、完整 RustBuild、冻结宿主、Apple 测试程序及上一轮空闲快照。使用 macOS arm64 和带 GIL 的 CPython 3.13。协调器保留正式的纯 Python wheel。隔离子进程通过 `-IBS` 仅加载已核验的候选包文件，并独占 DK 通道。不要将同名候选安装到协调器环境。

```sh
pixi run cargo test --locked --offline -p bleng-backend-apple --test rf_gatt --no-run --target-dir .work/cargo-target/p5-wheel
pixi run python -B -m tools.rf.pyo3_apple run HOST_DIR --pin HOST_PIN --slot a --image DK_DIR DK_PIN --wheel NATIVE_WHEEL WHEEL_PIN --central APPLE_BIN APPLE_PIN --snapshot IDLE_SHA256 --output NEW_DIR
pixi run python -B -m tools.rf.pyo3_apple verify NEW_DIR --pin PASS_PIN --source HOST_DIR --image DK_DIR --wheel NATIVE_WHEEL --central APPLE_BIN --binding PYTHON_RUN PYTHON_PASS_PIN
```

默认 `--scene read-once` 读取冻结的只读值，断连并核对资源清理。支持 `GattChannel` 的 wheel 可以选择 `--scene gatt` 验证读写、四种拒绝、通知和指示，或选择 `--scene cancellation` 验证挂起读取与排队取消。取消场景在同一隔离构建目录生成 `rf_timeout`。每轮使用新的证据目录和最近一次空闲快照。四张票据的批次结束后留足 60 秒保留期。

子进程核对一次复播、被动关闭与后续独立空闲检查。使用 `verify --binding` 和同一次启动的 Python 候选回执独立核实物理身份。GATT 与取消对照还需匹配场景和 Apple 可执行文件。详见[单次读取报告](../../docs/testing/reports/2026-12/2026-12-18-apple-pyo3.md)和[GATT 与排队取消对照](../../docs/testing/reports/2026-12/2026-12-18-apple-pyo3-gatt.md)。

<a name="挂起读取期间取消与超时"></a>

### 挂起操作期间取消与超时

沿用上面的 PyO3 命令，给 `run` 加 `--scene held-cancel` 或 `--scene held-timeout`，用 `--target` 单独选择操作。[隔离子进程](../../tools/rf/pyo3_worker.py)在确认 `held` 后取消宿主令牌，或等到 SDK 截止时间。两种场景均不发放行命令，SDK 必须返回对应异常。Apple 核对原命令在挂起 2000 毫秒后收到 ATT `0x0e`，在原连接与原 GATT 会话上复核后主动断连。

| 目标 | Apple 测试程序 | 原连接上的复核 |
|---|---|---|
| `read`（默认） | [rf_timeout](../../backends/apple/tests/rf_timeout.rs) | 再次读回冻结值。 |
| `write` | [rf_gatt](../../backends/apple/tests/common/held.rs) | 带响应写入前和收到错误后，分别读取并核对初值。 |
| `enable` | `rf_gatt` | CCC 保持 `0000`。用新的订阅 ID 开启后再关闭通知。 |
| `disable` | `rf_gatt` | ARM 前已开启通知。到期时 CCC 保持 `0100`。用新命令关闭原订阅。 |

`enable` 和 `disable` 默认使用 `--ccc-role updates`。添加 `--ccc-role indications` 可选择只支持指示的特征，其启用状态的 CCC 小端字节为 `0200`。Apple 测试会核对实际订阅模式。`read` 和 `write` 不接受 CCC 角色。

```sh
pixi run cargo test --locked --offline -p bleng-backend-apple --test rf_gatt --test rf_timeout --no-run --target-dir .work/cargo-target/p5-held-operations
pixi run python -B -m tools.rf.pyo3_apple run HOST_DIR --pin HOST_PIN --slot a --scene held-cancel --target write --image DK_DIR DK_PIN --wheel NATIVE_WHEEL WHEEL_PIN --central APPLE_BIN APPLE_PIN --snapshot IDLE_SHA256 --output NEW_DIR
```

每轮预留两分钟以上。新运行要求 `DeviceLease.verify_hold_expiry`。Apple 释放资源后，子进程使用原租约和已交付的票据摘要做一次只读复核。v3 场景要求 `nrfix-held-expiry-v2` 回执，核对目标、操作、前值与请求字节。板端决定须为 `hold-expiry`，无应用回调，值未变化，响应发送完成，所有引用已归零。保留 SDK 原始异常。子进程随后检查 `NotIdle`，持有物理锁静候 122 秒，再比较空闲快照与重新获租后的检查结果。

若 `failed.json` 记录 `stage=held-admission`，先查看 SDK 诊断，再判断是否涉及 Apple 发现。`Rejected` 且状态码为 `6` 表示板端返回 Busy。板端无法再接纳新所有者时，即使当前空闲也会出现此结果。保留失败，停止序列，在新租约下复核安装与空闲快照。受管复位需要另有授权，并为新启动重新取得 Python 参考记录。运行器不会自动复位。

离线复验时，给 `verify` 加 `--binding PYTHON_RUN PYTHON_PASS_PIN`，核对原操作与独立记录的物理启动。再加 `--swd BEFORE_JSON BEFORE_PIN AFTER_JSON AFTER_PIN WORKER_PIN`，核对两次空闲快照与完整镜像回读。提供紧邻本轮开始前和结束后的两份独立 `nrfix dk verify` 回执。完整核对返回 `binding_scope=operation+idle-boundaries`。[早期 v1 证据](../../docs/testing/reports/2026-12/2026-12-18-apple-native-retirement.md)需要同时传入两种选项才能确认物理关联，范围为 `idle-boundaries`。每轮使用独立证据目录。详见 [v2 实测结果与复验命令](../../docs/testing/reports/2026-12/2026-12-18-apple-pyo3-hold-expiry.md)。

复验整组时使用 `verify-matrix` 和独立固定摘要的[索引](../../docs/testing/reports/2026-12/2026-12-18-apple-held-operations.json)。按执行顺序列出 12 个目录和各自的通过回执摘要，再列出 13 份 SWD 回读摘要。回读文件名为 `swd-<generation>.json`。验证器逐轮复验，再核对会话、票据与终态摘要均未重复，场景无遗漏，相邻快照完全一致。详见[实测报告与命令](../../docs/testing/reports/2026-12/2026-12-18-apple-held-operations.md#offline-verification)。

### A 板 RESOLVE 应答丢失

[此实验](../../tools/rf/native_ack.py)使用单独核验的 nrfix **测试程序**，其中包含默认忽略的 `session::live_ack::observe_missing_resolve_reply`。Rust 传输测试层核对一次完整的五字节 ACK，将其截留在 SDK 之前。板端和 Central 执行真实读取或带响应写入。使用与参考运行相同的 Apple 程序，`read` 选 `rf_timeout`，`write` 选 `rf_gatt`。分别固定宿主归档、固件、SDK 测试程序和 Apple 程序的摘要。紧邻实验前后各核对一次实际安装字节。包含原始日志的同级 `NEW_DIR.private` 仅限原机留存。

```sh
pixi run python -B -m tools.rf.native_ack run HOST_DIR --pin HOST_PIN --target write --snapshot IDLE_SHA256 --image DK_DIR DK_PIN --native SDK_TEST SDK_TEST_PIN --central APPLE_BIN APPLE_PIN --output NEW_DIR
pixi run python -B -m tools.rf.native_ack verify NEW_DIR --pin PASS_PIN --source HOST_DIR --image DK_DIR --native SDK_TEST --central APPLE_BIN --binding PYTHON_RUN PYTHON_PIN --swd BEFORE_JSON BEFORE_PIN AFTER_JSON AFTER_PIN WORKER_PIN
```

保留 SDK 的 `Unconfirmed` 错误。对端离开后，观察者只读查询原操作。核对一次 ARM、一次 RESOLVE、零次 CLOSE、原票据、发送完成和同链实际读回值。为原租期届满预留两分钟以上。该场景在宿主传输边界模拟 ACK 丢失，物理串口故障需要独立验证。详见[候选 17 实测结果和离线复验命令](../../docs/testing/reports/2026-12/2026-12-18-apple-native-ack.md)。

### 板端省略 UART 应答后的 PyO3 复核

使用独立核验的 DK A 实验镜像，固定清单的 `inputs.rustflags` 中应有 `--cfg=nrfix_ack_lab`。每次启动，实验固件对序号为 1 的读和带响应写各省略第一次提交成功的 ACK。先用冻结 Python 宿主运行同一次启动的 `gatt` 参考场景。它的四次主动拒绝保留两个省略机会。等四个回执槽的保留期结束再运行下一项。使用常规 PyO3 wheel，写入选 `rf_gatt`，读取选 `rf_timeout`，前后分别核对空闲快照。

```sh
pixi run python -B -m tools.rf.pyo3_apple run LAB_HOST --pin HOST_PIN --slot a --scene resolve-timeout --target write --image LAB_DIR LAB_PIN --wheel WHEEL WHEEL_PIN --central CENTRAL CENTRAL_PIN --snapshot IDLE_SHA256 --output NEW_DIR
pixi run python -B -m tools.rf.pyo3_apple verify NEW_DIR --pin PASS_PIN --source LAB_HOST --image LAB_DIR --wheel WHEEL --central CENTRAL --binding PYTHON_GATT PYTHON_PIN --swd BEFORE_JSON BEFORE_PIN AFTER_JSON AFTER_PIN WORKER_PIN
```

工作进程只发送一次放行命令。保留 `UnconfirmedError` 及其 `TimeoutError` 原因，等 Central 释放后调用 `verify_resolution`。第二次复核必须得到 `FaultError`。分别核对原操作、前后空闲状态、122 秒静默和重新获租。即使复核成功也保留原失败。按授权交付流程回装已审核的常规镜像。详见[应答期限实测](../../docs/testing/reports/2026-12/2026-12-18-apple-pyo3-resolution.md)。

### Apple 连接期间原生宿主退出

仅在已授权的 DK 上执行[此场景](../../tools/rf/native_retirement.py)。先核对安装镜像与空闲快照，确保没有其他通道占用。独立构建支持等待宿主退出的 `rf_gatt`。Apple 读回冻结值后等待，协调器确认本轮 Connected 凭据，再终止自己启动的 CLI 子进程。随后 Apple 主动断连并核对资源释放。新进程只读等待板端原租期届满。请预留两分钟以上。

```sh
pixi run cargo test --locked --offline -p bleng-backend-apple --test rf_gatt --no-run --target-dir .work/cargo-target/p5-retirement
pixi run python -B -m tools.rf.native_retirement run HOST_DIR --pin HOST_PIN --slot a --snapshot IDLE_SHA256 --native NATIVE_BIN NATIVE_PIN --candidate-manifest DK_MANIFEST DK_PIN --central APPLE_BIN APPLE_PIN --output NEW_DIR
pixi run python -B -m tools.rf.native_retirement verify NEW_DIR --pin PASS_PIN --source HOST_DIR --binary NATIVE_BIN --manifest DK_MANIFEST --central APPLE_BIN --binding PYTHON_RUN PYTHON_PASS_PIN
```

每次使用新目录。`NEW_DIR.private` 包含凭据与原始日志，仅限本机留存。只共享脱敏后的 `NEW_DIR`。`verify --binding` 使用独立固定的 Python 会话核对同一物理启动。默认由 Apple 先离开，要求一次断连、一次已确认的广播恢复、租期届满与两份一致的最终检查。给 `run` 加 `--wait-expiry` 可让 Apple 保持原连接直到板端主动断开。该分支要求断连事件无本地命令，耗时落在 120–135 秒的观测窗口内，首次查询原所有者即得到过期的 Idle 报告。Apple 端只接受 Disconnected 或 CoreBluetooth 的外设断连 `CBErrorDomain/7`。连接超时和无关错误均会导致失败。代次增加一，复播次数为零。两种分支都拒绝复核时仍有连接或所有者改变的情形。

### Apple 同连接 Service Changed

[原生场景](../../tools/rf/native_change.py)先在格式 8 冻结宿主的模拟器上执行 ATT 发现，取得 CoreBluetooth 隐藏的 Service Changed 值句柄。实板核对真实句柄和当前 CCC。[Apple 测试](../../backends/apple/tests/common/service_changed.rs)在同一条连接上增加、移除服务，每次都要求原数据库失效、旧会话读取被拒绝、重新发现成功，并使用新会话读回预期值。

```sh
pixi run cargo test --locked --offline -p bleng-backend-apple --test rf_gatt --no-run --target-dir .work/cargo-target/p4-change
pixi run python -B -m tools.rf.native_change run HOST_DIR --pin HOST_PIN --slot a --snapshot IDLE_SHA256 --native NATIVE_BIN NATIVE_PIN --candidate-manifest DK_MANIFEST DK_PIN --central APPLE_TEST_BIN APPLE_PIN --output .work/comparison/native-change
pixi run python -B -m tools.rf.native_change verify .work/comparison/native-change --pin PASS_PIN --source HOST_DIR --binary NATIVE_BIN --manifest DK_MANIFEST --central APPLE_TEST_BIN --binding PYTHON_RUN PYTHON_PASS_PIN
```

使用隔离构建输出的可执行文件与独立保存的 SHA-256。初始快照来自最近一次核验通过的空闲检查或关闭回执。离线 `--binding` 使用同一次启动下的 Python 候选运行核对物理身份。见[实测报告](../../docs/testing/reports/2026-12/2026-12-18-apple-native-change.md)。

### 原生宿主批次

[原生批次](../../tools/rf/native_stream.py)复用相同的四种模式、Apple 测试、逐条顺序和退订后检查。起始 `snapshot_sha256` 来自已经核验的 `nrfix inspect` 或上次成功关闭的回执。原生 CLI 校验冻结的 `profile.bin`，在新租约中核对空闲快照后才会启播。后续每批使用上一批关闭时的快照。`publish-first` 在板端确认接收 `PUBLISH` 后触发 Central 读取，随后协调器等待发布完成。

```sh
pixi run python -B -m tools.rf.native_stream run HOST_DIR --pin HOST_PIN --slot a --native NATIVE_BIN NATIVE_PIN --candidate-manifest DK_MANIFEST DK_PIN --snapshot IDLE_SHA256 --mode notification --size 100 --batches 10 --output .work/streams/native-notification
pixi run python -B -m tools.rf.native_stream verify .work/streams/native-notification --pin PASS_PIN --source HOST_DIR --binary NATIVE_BIN --manifest DK_MANIFEST --central APPLE_TEST_BIN --binding PYTHON_RUN PYTHON_PASS_PIN
```

可选的 `--binding` 使用同一次启动下、摘要独立保存的 `candidate_apple --protocol candidate` 结果，逐批核对物理设备和启动身份。缺少独立记录时，汇总明确返回 `binding_verified=false`。原始制品、回执和日志保留在本机。出现不一致时先停止并复核现场，再另开新序列。实测见[原生批次报告](../../docs/testing/reports/2026-12/2026-12-18-apple-native-stream.md)。

## 更新 `nrfix` 依赖包

安装 Pixi 环境前，用 Python 3.11+ 运行 `python -m tools.fixture_runtime`，检查 `pixi.toml` 指定的路径，并核对 wheel 的 SHA-256 与目录名是否一致。

升级时可以下载正式 wheel 并核对同版本的发布摘要，也可以在 `nrfix` 中构建候选。

```text
pixi run --frozen just verify dist-check
```

将受审 wheel 复制到以其完整小写 SHA-256 命名的目录中，更新 `pixi.toml` 的 `nrfix` 路径。同版本重新构建也要更新路径。原 `nrftest` wheel 作为历史回放的测试输入保留，Pixi 只安装 `nrfix`。在 BLEngine 中执行以下检查。

```sh
python -m tools.fixture_runtime
pixi lock
pixi install --locked
pixi run --locked just peripheral::profiles-check test::tools-fixture
```

共同审核 wheel、依赖清单、锁文件与有意调整的配置。`peripheral::profiles-check` 核验已安装的 SDK，并将包内 A/B 配置和契约与仓库中的冻结副本逐字节比对，无需硬件。复验和历史记录清点见[移动端场景指南](../../docs/testing/mobile-scene-lanes.zh-CN.md)。

[v1 声明](nrf52840/firmware/images/README.zh-CN.md)以及已退役的 Android Peripheral、BLESS 和 QEMU [测试报告](../../docs/testing/reports/README.zh-CN.md)仅供历史查证。
