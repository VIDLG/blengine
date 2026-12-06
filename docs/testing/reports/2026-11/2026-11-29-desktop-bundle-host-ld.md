# 桌面样例的 `.app` 打包：宿主 `ld` 问题与 debug 打包路径（2026-11-29）

这是**环境**记录，不是产品缺陷，也不改变任何门禁。

## 现象

`pixi run just tauri::quickstart-bundle`（release profile）在本机失败，首个错误可能是
`can't find crate for phf_macros` / `zerofrom_derive` / `darling_macro`，`-v` 时能看到真因：

```
error: .../release/deps/libserde_derive-<hash>.dylib:
  dlopen(...): tried: '...' (mis-aligned LINKEDIT string pool, fileOffset=0x002D284C)
```

即 **release profile 链接出来的 proc-macro dylib 无法被 dyld 加载**，于是依赖它们的宏 crate
（serde、phf、darling、zerofrom、displaydoc、thiserror、derive_more…）一律编译失败。

## 复现与排除

- 清空 `.work/cargo-target/release` 后用 **pinned 工具链**（pixi 的 rustc 1.95.0）重跑，仍然失败；
  与本机 ambient 的 rustc 1.98.1 无关。
- 同一 target dir 里 **debug** profile 的 46 个 `*.dylib` 全部可 `dlopen`，9 个 release proc-macro
  dylib 全部不可。同一目录里 `ld` 都是 `ld-27106.1`。
- `codesign -f -s -` 重新签名不改变结果（失败信息里是 LINKEDIT 偏移未 8 字节对齐，不是签名问题）。
- 其它 lane 不受影响：`apple::consumer-bleng-macos`、`ffi::android-*`、`react-native::*`、`tauri::gate`、
  `desktop::*` 全部照常通过（它们的 Rust 产物不落在这个 `release/deps` 里）。

结论：本机 Xcode 的 `ld` 在 **release profile + 这个 target dir** 下产出了 dyld 拒绝的 Mach-O。
升级/回退 Xcode command line tools 后应重试；在此之前，**release `.app` 打包不是可验证步骤**。

## 可用路径：debug `.app`

`cargo-tauri build --debug` 走 debug profile，产物可加载：

```sh
cd examples/tauri-quickstart
BLEHUB_APPLE_UNIFFI_PACKAGE_PATH=<repo>/.work/staged/apple-production-bindings \
  pixi run cargo-tauri build --debug --features apple-backend --bundles app
# → .work/cargo-target/debug/bundle/macos/BleHub.app
```

该 bundle 的 Apple 链接由本仓库自己的检查确认：

```
python -m tools.desktop_apple_link verify \
  .work/cargo-target/debug/bundle/macos/BleHub.app/Contents/MacOS/bleng-tauri-quickstart
# verified Apple backend linkage
```

它是 **未签名（linker ad-hoc）的 debug bundle**，不带任何发布含义；但它的 TCC 身份是 bundle 自己的
ad-hoc 身份，与 `.work/cargo-target/debug/bleng-desktop`、与终端启动的进程都不同——正是
「bundled/signed TCC 身份」这条 open item 需要人点一次 Allow 的对象。

## 与计划的关系

桌面端是**样例 lane，不是发布**（`.plan/PLAN.md` §5.7）：不打包、不签名、不公证、不发布，
`tauri::quickstart-bundle` 是门禁之外的可选人工演示步骤。因此本记录不阻塞任何 gate，也不构成
冻结条件；只保证下一个人不会把它当产品回归重新诊断一遍。
