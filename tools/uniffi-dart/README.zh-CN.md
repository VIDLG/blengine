# `tools/uniffi-dart/` — Flutter `dart:ffi` 绑定生成器（`uniffi-dart`）工具链

[English](README.md) · [简体中文](README.zh-CN.md)

[`flutter_bleng`](../../integrations/flutter-bleng/README.zh-CN.md) 的 `dart:ffi` 绑定代码直接从 `crates/bleng-ffi` 编译产物生成，使用锁定的分支仓库 [`VIDLG/uniffi-dart`](https://github.com/VIDLG/uniffi-dart)（分支 `vidlg/uniffi-0.32.2`，Tag `0.32.2-vidlg.1`）。**严禁手工编辑任何生成文件。**

## 生成文件与手写源码边界

- **自动生成（按确定性顺序先 `--crate bleng_core` 后 `--crate bleng_ffi` 生成，只可重生成）**：
  - `integrations/flutter-bleng/lib/src/generated/bleng_core.dart`
  - `integrations/flutter-bleng/lib/src/generated/bleng_ffi.dart`
  - `integrations/flutter-bleng/lib/src/generated/uniffi_runtime.dart`（仅依赖官方 `package:ffi`，零第三方 Dart 运行时包依赖）
  - `integrations/flutter-bleng/lib/src/generated/SHA256SUMS`
- **手写维护源码**：
  - `integrations/flutter-bleng/hook/build.dart`（Dart Native Assets 符号载体映射）
  - `integrations/flutter-bleng/lib/src/facade/**`（与 RN / Tauri 机械对齐的 Dart 门面层）
  - `integrations/flutter-bleng/{android,ios,macos}/**`（极薄生命周期原生插件）

## 维护者构建与无漂移门禁

```sh
# 首次构建：拉取锁定版 VIDLG/uniffi-dart 并在 .work/uniffi-dart-port 下编译生成器（亦支持 UNIFFI_DART_REPO_PATH 离线构建）
pixi run just flutter::uniffi-dart-build-port

# 在经评审的 ABI 变更后重新生成，或单独运行无漂移校验：
pixi run just flutter::generate
pixi run just flutter::generated-check
```

## Fork 维护与上游同步策略

与 [`tools/ubrn/`](../ubrn/README.zh-CN.md) 遵循完全一致的最小分支规范：
- **`main`**：上游 `Uniffi-Dart/uniffi-dart` 的纯净 `--ff-only` 镜像；
- **`vidlg/uniffi-0.32.2`（`0.32.2-vidlg.1`）**：基于上游 `main` 合入 PR `#149`（UniFFI `0.32.2`、`ForeignBytes`、`Box<T>`、`Set<T>` 支持）与 PR `#196`（修复名称含 `"Error"` 的非异常结构体判定）；
- **退出条件**：上游合入上述两项 PR 并发布 `0.32+` 版本后，将 `build-port.sh` 切回上游并退役本 Fork。
