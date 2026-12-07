# `tools/ubrn/` — React Native JSI 绑定生成器（`ubrn`）工具链

[English](README.md) · [简体中文](README.zh-CN.md)

[`@blengine/react-native-bleng`](../../integrations/react-native-bleng/README.zh-CN.md) 的 TypeScript 与 C++ JSI 绑定代码由 `uniffi-bindgen-react-native`（`ubrn`）直接从 `crates/bleng-ffi` 生成。由于上游 `ubrn` 仍停留在 UniFFI `0.31`，且本工程包含经典的 JSI C++ 回调跨线程安全、热重载隔离与缓冲区生命周期修复，绑定统一由我们锁定的分支仓库 [`VIDLG/uniffi-bindgen-react-native`](https://github.com/VIDLG/uniffi-bindgen-react-native)（Tag `0.32.2-vidlg.1`）生成，**严禁手工编辑生成目录**。

## 生成文件与手写源码边界

- **自动生成（只允许整目录删除重生成）**：
  - `integrations/react-native-bleng/src/generated/*.ts`
  - `integrations/react-native-bleng/cpp/generated/*.{cpp,hpp}`
  - `integrations/react-native-bleng/cpp/includes/*.h`
- **手写维护源码**：
  - `android/src/main/cpp/bleng_bridge.cpp`（Android JNI 挂载入口）
  - `ios/NativeBlengBridge.{h,mm}`（iOS ObjC++ JSI 挂载与 `retain`/`retire` 转发）
  - `specs/**` 与除 `src/generated/` 外的 `src/**`

## 维护者构建与一致性校验命令

```sh
# 首次构建：拉取锁定版 VIDLG/uniffi-bindgen-react-native 并在 .work/ubrn-port 下编译 CLI
pixi run just react-native::ubrn-build-port

# 在经评审的 ABI 变更后重新生成，或单独运行无漂移校验：
pixi run just react-native::ubrn-generate
pixi run just react-native::ubrn-generated-check
```

## Fork 最小分支维护原则

1. **`main` 分支保持纯净**：仅做上游 `jhugman/uniffi-bindgen-react-native` 的 `--ff-only` 快进镜像，绝不直接向 `main` 提交定制补丁。
2. **单一定制分支与不可变 Tag**：定制补丁统一维护在 `vidlg/uniffi-0.32.2` 分支并打不可变 Tag（`0.32.2-vidlg.1`），不改变 `@ubjs/core@0.31.0-8` JS 运行时包。
3. **退出条件**：待上游正式发布支持当前 UniFFI 版本且合入 `#548` / `#549` 修复的版本后，将 `build-port.sh` 切回上游并退役本 Fork。
