# Android 后端与真机验证指南

[English](android.md) · [简体中文](android.zh-CN.md)

## 架构与验证链路总览

BLEngine 在 Android 平台只有**唯一一套**低功耗蓝牙实现：[`backends/android`](../../backends/android/README.zh-CN.md)（`bleng-backend-android`，minSdk 31），将所有蓝牙状态机、单连接串行 GATT 队列与看门狗收敛在纯 Rust 内，仅通过极薄的机械 Java 接缝（`BlengSeam.java` 与系统绑定的 `CompanionDeviceService.java`）对接 Android Framework。三大移动跨端框架共用这一套后端：

```mermaid
flowchart LR
    Rust["backends/android"] --> AAR["dev.blengine:bleng AAR"]
    AAR --> RN["RN Release APK"]
    AAR --> FL["Flutter Release APK"]
    Rust --> TR["Tauri Android APK"]
    RN --> R8["minified_seam (28/28)"]
    FL --> R8
    TR --> R8
    R8 --> RF["tools.rf 18 场景 RF"]
```

| 验证链路 | 执行入口 | 验证的契约边界 |
|---|---|---|
| **Rust 后端状态机单测** | `pixi run cargo test -p bleng-backend-android` | 单连接串行 GATT 队列、超时看门狗、取消回执、MAC/UUID 映射与锁外回调投递 |
| **预编译 `dev.blengine:bleng` AAR** | `pixi run just ffi::android-bleng-build`（复审：`just ffi::android-bleng-audit`） | 产出并审计单一原生镜像（`libbleng_ffi.so` 仅导出 `bleng_core` + `bleng_ffi`）+ `BlengSeam.java` + `CentralLifetime.java` |
| **R8 混淆 DEX 字节码接缝审计** | `just react-native::formal-host-android-minify`、`just flutter::consumer-android-minify`、`just tauri::quickstart-android-minify` | 强制开启 R8 混淆构建 Release APK 并离线扫描 DEX（`minified_seam --expect-minified`），断言 `BlengSeam` 全部 **28/28** 个 JNI 方法未被裁剪 |
| **引擎热重载与 CDM 在场门禁** | `just react-native::formal-host-android-engine-reload <serial>`、`formal-host-android-companion-presence <serial>` | 真机验证 `ReactHost.reload()` 旧 Owner 退役不阻塞新会话，以及 `CompanionDeviceService` 在场/离场事件流转 |
| **托管 18 场景真机射频（RN / Flutter / Tauri）** | `just react-native::formal-host-android-managed-sequence`、`just flutter::consumer-android-managed-sequence`、`just tauri::android-managed-sequence` | 物理 Android 蓝牙控制器对接经实时鉴证的 nRF52840 Multifunction Fault v2 BTP 外设，跑通全部 18 个共享场景 |

## 为什么离线 R8 `minified_seam` 门禁必不可少

Rust 侧通过 JNI `GetStaticMethodID` 按方法名反射调用 `BlengSeam` 的静态入口。R8 静态分析器看不到跨 `.so` 边界的 JNI 字符串引用——一旦下游消费漏掉 `consumer-rules.pro` 保留规则，R8 会在混淆后的 Release 包中静默裁掉 28 个方法中的 26 个（而 Debug 或未开启混淆的构建却完全感知不到）。`minified_seam.py` 无需连接任何手机即可直接解析 APK 内的 DEX 字节码，同时断言“APK 确实经过了 R8 混淆”且“28/28 个 JNI 入口签名完整保留”。

## 零硬件离线验证命令

```sh
pixi run cargo test -p bleng-backend-android           # Android 后端队列、看门狗与错误映射单测
pixi run just ffi::android-bleng-build                 # 构建 AAR 并执行 ELF 单镜像符号审计
pixi run just react-native::formal-host-android-minify # RN R8 混淆构建 + 28/28 JNI 接缝审计
pixi run just flutter::consumer-android-minify         # Flutter R8 混淆构建 + 28/28 JNI 接缝审计
pixi run just test::tools                              # 场景计划 Schema、驱动守卫与 BTP 协议单测
pixi run just peripheral::nrf52840-test                # nRF52840 v2 BTP 宿主驱动单元测试
```

## 真机射频前置条件与判决规则

三端统一上机顺序、`--tier gate|full` 分档与 `manual-bonding` 配对弹窗专项详见 [移动端 3×2 进程内射频场景链路](mobile-scene-lanes.zh-CN.md)：

- **干净的手机现场**：屏幕保持亮屏解锁、蓝牙已开启、被测包已预先停止（`adb -s <serial> shell am force-stop <app-id>`）；驱动拒绝接管已在运行的进程或被占用的手机/开发板租约。
- **实时鉴证的 v2 BTP 外设**：连接烧录有 nRF52840 Multifunction Fault v2 固件的开发板，并与 `tests/peripherals/nrf52840/firmware/{contracts,profiles}/` 下受审契约及 Profile 严格一致。
- **Android 30 秒 5 次扫描节流保护**：`managed-sequence` 已自动在扫描密集型场景间留出冷却间隔，防止触发系统 `AppScanStats` 静默丢弃第 6 次扫描。
- **封存证据与离线复核**：仅当应用首屏固定机器面跑通计划全部步骤、BTP 外设回执吻合且清理阶段 `cleanup_errors=[]` 时才判定 `passed`。任何封存证据包均可通过 `pixi run python -m tools.rf.evidence <attempt_dir>` 离线复核。
