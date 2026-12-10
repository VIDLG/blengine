# ubrn 桥：分层、时序与关键点

本文说明 `@blengine/react-native-bleng` 的原生面：React Native 的 TurboModule 体系如何把它拉起，胶水文件各自负责什么，以及哪些边界不能挪。Android 与 iOS 用的是同一条 ubrn 路径：相同的生成 C++、相同的 Rust owner，只有“把 JSI host object 写进运行时”和“引擎销毁”这两件事是平台代码（Android 的 JNI、iOS 的 ObjC++）。

## 1. 先建立心智模型

React Native 的“原生模块”由四个概念拼起来，缺一不可：

- **ReactPackage**：一个进程级的清单，回答“这个 npm 包贡献了哪些原生模块”。它本身不处理业务。
- **TurboModule**：一个按名字注册、由 `TurboModuleManager` 管理的原生对象。JS 调用它，它也能收到引擎销毁通知。
- **codegen**：从 `specs/*.ts` 生成 Java 抽象类（Kotlin 实现它）和 C++ 转发层（把 JS 调用送到 Java）。
- **autolinking**：Gradle 在构建期扫描依赖，把上面的东西自动接进 App，调用方不用手写 `new XxxPackage()`。

后两者都是**构建期生成物**，不要手改；前两者是**运行期对象**。

## 2. 构建期：谁生成什么

1. `integrations/react-native-bleng/package.json` 的 `codegenConfig` 让 RN codegen 生成：
   - `NativeBlengBridgeSpec.java`：Kotlin 模块的抽象基类，方法签名来自 `specs/NativeBlengBridge.ts`；
   - `BlengBridge.h`：`NativeBlengBridgeSpecJSI : JavaTurboModule`，以及 `BlengBridge_ModuleProvider`；
   - 上述 C++ 的 JNI 转发实现。
2. RN Gradle 插件在 App 侧生成：
   - `PackageList.java`：含 `new dev.blengine.reactnative.BlengReactNativePackage()`；
   - `autolinking.cpp`：含 `BlengBridge_ModuleProvider(moduleName, params)`；
   - `ReactNativeApplicationEntryPoint.java`。
3. ubrn 生成（检入仓库，不随 App 生成）：`src/generated/*.ts`、`cpp/generated/*.cpp|hpp`、`cpp/includes/*.h`。

## 3. 运行期时序

1. App 进程启动，`MainApplication.reactHost` 第一次被取用：`getDefaultReactHost(context, PackageList(this).packages)` 构造 `BlengReactNativePackage`（每进程一次）。
2. Activity 建立 React 实例：`ReactInstance` 把 packages 交给 `TurboModuleManagerDelegate`，再建 `TurboModuleManager`。
3. delegate 读 `getReactModuleInfoProvider()`。`needsEagerInit=true` 使得模块在 JS 启动前就 `getModule("NativeBlengBridge")` → 构造 `NativeBlengBridgeModule`，其 `init` 执行 `ensurePlatformLoaded()`：加载 `libbleng_ffi.so` → `BlengSeam.initialize(context)` → 加载 `libbleng_bridge.so`。
4. JS 加载 bundle：`TurboModuleRegistry.getEnforcing('NativeBlengBridge')` → `TurboModuleManager` → `BlengBridge_ModuleProvider` → `NativeBlengBridgeSpecJSI`。之后每次调用由它经 JNI 转到 Kotlin。
5. `install()` 是同步方法，在 JS 线程执行：C++ 把 `NativeBlengCore`、`NativeBlengFfi` 两个 JSI 全局写进当前 Hermes runtime；生成的 TS 命名空间随即 `initialize()` 校验 contract 与各 namespace 的校验和。
6. JS 把 `Central` 的单调 64 位 `ownerId`（十进制字符串）交给 `hold()`：Kotlin 解析后向镜像的多槽注册表登记持仓并记录 `(ownerId -> token)`。
7. 引擎重载或销毁：`TurboModuleManager` 对 TurboModule 调 `invalidate()`，Kotlin 用 token 调镜像的 `retire()`；镜像在 10 秒预算内 `Central::shutdown`，返回结果为 `0` 即干净退出。
8. 新引擎重复第 3–6 步。旧引擎迟到的 retire 携带旧 token，镜像拒绝（`4`），不会关掉新引擎的 owner。

## 4. 四个文件，各自的关键点

| 文件 | 运行次数 | 只做这些 |
| --- | --- | --- |
| `BlengReactNativePackage.kt` | 每进程一次 | 声明模块名、类名、`isTurboModule`、`needsEagerInit`；根据名字返回模块实例 |
| `bridge/NativeBlengBridgeModule.kt` | 每个 JS 引擎一次 | 加载两个 `.so`、`install()` 转 C++、`hold()`/`retire()` 转镜像、`invalidate()` 时持仓退出 |
| `android/src/main/cpp/bleng_bridge.cpp` | 静态库，无实例 | 解出 `jsi::Runtime*` 与 `CallInvoker`，调用两个 `registerModule` |
| `crates/bleng-ffi/src/retention/android.rs` + `CentralLifetime.java` | 每进程多槽注册表 | 按 `ownerId` 持仓 `Arc<Central>`、发 token、在预算内 shutdown |

关键点：

- **`needsEagerInit` 不是性能选项**：`install()` 是同步调用，模块必须在 JS 执行到 bootstrap 之前已经存在。
- **`isTurboModule=true` 不是标签**：只有 TurboModule 会收到 `invalidate()`，这是 owner 退出的唯一可靠时机。
- **Kotlin 不保存生命周期状态**：token 只是一个数字；owner 在镜像里。Kotlin 崩溃、线程调度或顺序变化都不会导致“谁关了谁”的歧义。
- **C++ 只做安装**：JSI 全局、`registerModule` 和 `CallInvokerHolder` 都是 C++/fbjni 的 API，Java 与 Rust 都够不到。
- **镜像负责关闭**：句柄表在镜像进程内，`shutdown` 是 async 且有界；这两件事放回桥里就只能手写 ABI 和轮询。

## 5. JS 层：一个公共外观，两套平台入口

公开的 `createBlengCentral()` 只有一份扁平实现（`src/facade/central.ts` 中的 `CentralOwner`）：先构造 JS 外观，`initialize()` 时再按 `Platform.OS` 选择 `Central.nativeApple()` 或 `Central.nativeAndroid()` 装配 Rust owner，两者形状一致，只差平台后端。

`specs/NativeBlengBridge.ts` 专供 RN TurboModule codegen；全部公开 TypeScript 能力类型集中在 `src/types/*.ts`，`src/index.ts` 只用 `export type` 再导出，编译期完全擦除。

macOS/iOS 的 podspec 只编译 `ios/NativeBlengBridge.{h,mm}` 与 `cpp/generated`、`cpp/includes`；Android 编译 `android/src/main/cpp/bleng_bridge.cpp` 与同一份生成物。`nitrogen/`、`nitro.json`、`*.nitro.ts` 和 Swift 桥已删除。

## 6. 为什么不能把 C++ 换成 Rust

`installBindings` 需要两样东西：

- `jsi::Runtime*`：可以从 `JavaScriptContextHolder` 拿到裸指针；
- `CallInvoker`：藏在 `CallInvokerHolderImpl` 这个 fbjni hybrid 对象里，Java 侧没有 getter，只有 C++ 的 `static_ref_cast(...)->cthis()->getCallInvoker()` 能取。

而 ubrn 的 `registerModule(rt, invoker)` 本身是 C++。把 JNI 换成 Rust 之后仍然需要一个 C++ 的 `registerModule` 包装，只会多一层语言边界。因此 `bleng_bridge.cpp` 的存在是结构性的，不是历史遗留。iOS 的 `NativeBlengBridge.mm` 同理：它拿到的是 `ObjCTurboModule::InitParams` 里的 `jsInvoker`，同样只能由 C++ 侧安装。

相反的，`hold`/`retire` 与 JSI 无关，只和 UniFFI 对象生命周期有关，所以它属于镜像。这样 C++ 里不再出现任何 UniFFI 符号、`RustBuffer` 或 future 轮询。

## 7. 观测与失败

- `install()` 返回镜像的 contract（本树为 `30`）；`-1` 表示运行时或 holder 不可用，TS bootstrap 会直接失败而不是继续。
- `hold()` 返回正 token；负数表示句柄不可用。
- `retire()` 返回 `0` 干净、`1` 没有持有、`2` 超时、`3` owner 报错、`4` token 过期。
- Android 日志的 tag 是 `NativeBlengBridge`。一次正常的引擎重载应看到：

```text
install contract=30
hold pointer=... token=1
retire reason=invalidate token=1 outcome=0
install contract=30
hold pointer=... token=2
```

## 8. 修改边界

- **新增一个 JS 方法**：先改 `specs/NativeBlengBridge.ts`，再实现 Kotlin；codegen 与 C++ 转发自动生成。
- **改 ubrn 的命名空间/版本**：重生成 `src/generated` 与 `cpp/generated`，不要手改。
- **改 owner 生命周期**：只动镜像的 `crates/bleng-ffi/src/retention/` 与其单测；Kotlin 的 token 语义不变。
- **换后端/加平台**：Android 的自动链接与 AAR 依赖是包形状的一部分；不要改成“纯 C++ 依赖”，那会失去 `dev.blengine:bleng` 这个发布通道。
