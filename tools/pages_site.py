"""Generate the bilingual (English / Simplified Chinese) GitHub Pages site for BLEngine.

Produces a zero-external-CDN static site under `.work/pages-site/` (default) and optionally mounts
the generated React Native TypeDoc site under `<out>/api/react-native/`. All source comments remain
English while the rendered homepage provides an instant client-side EN / zh-CN toggle.
"""

from __future__ import annotations

import argparse
import html
import shutil
import stat
import tempfile
from pathlib import Path

from tools.packaging import release_assets
from tools.pages_site_assets import (
    APP_JS,
    CLI_SNIPPET,
    FLUTTER_SNIPPET,
    RN_SNIPPET,
    STYLES_CSS,
    TAURI_SNIPPET,
)

PROJECT_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_OUT = PROJECT_ROOT / ".work" / "pages-site"
DEFAULT_TYPEDOC = PROJECT_ROOT / "integrations" / "react-native-bleng" / "site" / "api"
REPO_URL = "https://github.com/VIDLG/blengine"


def read_version(root: Path = PROJECT_ROOT) -> str:
    return (root / "VERSION").read_text(encoding="utf-8").strip()


def _release_cards(version: str) -> str:
    descriptions = {
        release_assets.REACT_NATIVE: (
            "React Native JSI package for iOS and Android.",
            "React Native JSI 包，支持 iOS 和 Android。",
        ),
        release_assets.TAURI: (
            "Tauri 2 guest with bundled types. Use the matching tauri-plugin-bleng Rust plugin and grant the required permissions.",
            "Tauri 2 前端包内含类型定义。请配套使用同版本的 tauri-plugin-bleng Rust 插件并授予所需权限。",
        ),
        release_assets.FLUTTER: (
            "Flutter FFI plugin for Android, iOS and macOS.",
            "Flutter FFI 插件，支持 Android、iOS 和 macOS。",
        ),
        release_assets.ANDROID: (
            "Local Maven repository for React Native and Flutter. Extract it and point Gradle at repo/ to resolve dev.blengine:bleng.",
            "React Native 和 Flutter 共用的本地 Maven 仓库。解压后在 Gradle 中配置 repo/ 目录以解析 dev.blengine:bleng。",
        ),
        release_assets.DESKTOP: (
            "Apple Silicon CLI with BLE daemon, Dashboard and MCP over stdio.",
            "Apple Silicon 命令行工具，内置 BLE 守护进程、Dashboard 和 MCP stdio。",
        ),
        release_assets.APPLE: (
            "SwiftPM downloads and verifies this shared binary for React Native iOS and Flutter iOS and macOS.",
            "React Native iOS 和 Flutter iOS、macOS 共用的静态库，由 SwiftPM 自动下载并校验。",
        ),
    }
    cards = []
    for archive in release_assets.ARCHIVES:
        en, zh = descriptions[archive]
        cards.append(
            f'<div class="release-item"><code>{html.escape(archive.filename(version))}</code>'
            f'<p><span class="i18n-en">{html.escape(en)}</span>'
            f'<span class="i18n-zh">{html.escape(zh)}</span></p></div>'
        )
    return "\n        ".join(cards)


def render_index_html(version: str, *, has_typedoc: bool) -> str:
    esc_ver = html.escape(version)
    # The already published v0.3.0 has different filenames and seven archives.
    preview = version == "0.3.0"
    release_cards = _release_cards("x.y.z" if preview else version)
    release_title = "Next release" if preview else f"Release v{esc_ver}"
    release_title_zh = "下一版发布产物" if preview else f"v{esc_ver} 发布产物"
    typedoc_href = (
        "./api/react-native/index.html"
        if has_typedoc
        else f"{REPO_URL}/blob/main/integrations/react-native-bleng/API.md"
    )
    return f"""\
<!doctype html>
<html lang="en" data-lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>BLEngine — Rust-First Cross-Platform BLE Central Stack</title>
  <meta name="description" content="Pure-Rust BLE Central engine for React Native, Flutter, Tauri 2, and Desktop with bounded pull cursors, two-phase operations, and zero-copy FFI." />
  <link rel="stylesheet" href="./styles.css" />
  <script src="./app.js" defer></script>
</head>
<body>
  <header class="navbar">
    <div class="container navbar-inner">
      <a class="brand" href="./">
        <span class="brand-mark">B</span>
        <span>BLEngine</span>
        <span class="version-pill">v{esc_ver}</span>
      </a>
      <nav class="nav-links">
        <a class="hide-mobile" href="#architecture">
          <span class="i18n-en">Architecture</span><span class="i18n-zh">四层架构</span>
        </a>
        <a class="hide-mobile" href="#quickstart">
          <span class="i18n-en">Quickstart</span><span class="i18n-zh">快速上手</span>
        </a>
        <a class="hide-mobile" href="#capabilities">
          <span class="i18n-en">Capabilities</span><span class="i18n-zh">平台能力</span>
        </a>
        <a class="hide-mobile" href="#releases">
          <span class="i18n-en">Packages</span><span class="i18n-zh">发布产物</span>
        </a>
        <a href="{REPO_URL}" target="_blank" rel="noopener">GitHub</a>
        <button id="lang-toggle" class="lang-btn" type="button">简体中文</button>
      </nav>
    </div>
  </header>

  <main class="container">
    <div class="hero">
      <div class="eyebrow">
        <span class="i18n-en">Pure-Rust CoreBluetooth &amp; Android BLE · MIT Licensed</span>
        <span class="i18n-zh">纯 Rust CoreBluetooth 与 Android 蓝牙内核 · MIT 开源协议</span>
      </div>
      <h1>
        <span class="i18n-en">One Deterministic BLE Central Stack for React Native, Flutter, Tauri 2 &amp; Desktop</span>
        <span class="i18n-zh">一套纯 Rust 低功耗蓝牙引擎，统一驱动 React Native、Flutter、Tauri 2 与桌面端</span>
      </h1>
      <p class="lead">
        <span class="i18n-en">
          One canonical contract, one async Tokio actor, pure-Rust OS backends, and thin generated JSI / <code>dart:ffi</code> / Tauri IPC bindings. Two-phase commands, bounded fail-closed pull cursors, and unified error codes across every platform.
        </span>
        <span class="i18n-zh">
          一份规范契约、一个异步 Tokio 运行时、纯 Rust 原生蓝牙后端，配合零手写业务胶水的 JSI / <code>dart:ffi</code> / Tauri IPC 极薄绑定。统一两阶段提交、有界拉取游标与同源结构化错误码。
        </span>
      </p>
      <div class="cta-row">
        <a class="btn btn-primary" href="{REPO_URL}/releases/tag/v{esc_ver}">
          <span class="i18n-en">Download Release v{esc_ver}</span>
          <span class="i18n-zh">下载 v{esc_ver} 发布产物</span>
        </a>
        <a class="btn btn-secondary" href="#quickstart">
          <span class="i18n-en">Explore 4-Framework Quickstart</span>
          <span class="i18n-zh">查看四端接入示例</span>
        </a>
        <a class="btn btn-secondary" href="{typedoc_href}">
          <span class="i18n-en">React Native TypeDoc</span>
          <span class="i18n-zh">RN TypeDoc 类型文档</span>
        </a>
        <a class="btn btn-secondary" href="{REPO_URL}/blob/main/README.zh-CN.md">
          <span class="i18n-en">Full Bilingual Docs</span>
          <span class="i18n-zh">阅读完整中文文档</span>
        </a>
      </div>

      <div class="pillars">
        <div class="card">
          <h3>
            <span class="i18n-en">4-Layer Pure-Rust Core</span>
            <span class="i18n-zh">严格四层纯 Rust 架构</span>
          </h3>
          <p>
            <span class="i18n-en">CoreBluetooth directly via <code>objc2</code> on Apple and Rust behind a mechanical <code>BlengSeam</code> on Android—no Swift or Kotlin BLE state machines.</span>
            <span class="i18n-zh">Apple 端经 <code>objc2</code> 直连 CoreBluetooth，Android 端在纯 Rust 内收敛全部状态机与串行 GATT 队列，零双端逻辑分叉。</span>
          </p>
        </div>
        <div class="card">
          <h3>
            <span class="i18n-en">Bounded Pull Cursors</span>
            <span class="i18n-zh">有界背压拉取游标</span>
          </h3>
          <p>
            <span class="i18n-en">Scans and notifications use bounded pull cursors (<code>nextEvent</code>) instead of unbounded push events—never dropping packets silently.</span>
            <span class="i18n-zh">扫描与通知全面采用有界拉取游标（<code>nextEvent</code>）替代无界事件广播，溢出显式报告 <code>overflowed</code>，绝不静默丢包。</span>
          </p>
        </div>
        <div class="card">
          <h3>
            <span class="i18n-en">Zero-Toolchain Binaries</span>
            <span class="i18n-zh">免工具链预编译分发</span>
          </h3>
          <p>
            <span class="i18n-en">React Native and Flutter share the <code>BlengFfiNative</code> XCFramework and <code>dev.blengine:bleng</code> AAR.</span>
            <span class="i18n-zh">React Native 与 Flutter 共用 <code>BlengFfiNative</code> XCFramework 和 <code>dev.blengine:bleng</code> AAR。</span>
          </p>
        </div>
        <div class="card">
          <h3>
            <span class="i18n-en">18-Scene Hardware RF Suite</span>
            <span class="i18n-zh">18 场景真机射频门禁</span>
          </h3>
          <p>
            <span class="i18n-en">Verified in-process across Android &amp; iPhone against standalone nRF52840 Multifunction Fault v2 (<code>nrfix</code> COBS + CRC-32) hardware fixtures.</span>
            <span class="i18n-zh">通过进程内原子文件 IPC 驱动 Android 与 iPhone 真机对接 nRF52840 Rust/Embassy（<code>nrfix</code>）故障注入固件，覆盖断链恢复与 ATT 拒绝。</span>
          </p>
        </div>
      </div>
    </div>

    <section id="architecture">
      <div class="section-head">
        <h2>
          <span class="i18n-en">4-Layer Architecture (L0–L3)</span>
          <span class="i18n-zh">四层统一架构拓扑（L0–L3）</span>
        </h2>
        <p>
          <span class="i18n-en">Mechanically enforced by <code>tools/tests/test_layering.py</code> and cross-surface parity checks (<code>just binding::api-parity</code>).</span>
          <span class="i18n-zh">由 <code>tools/tests/test_layering.py</code> 依赖方向测试与 <code>just binding::api-parity</code> 多端对齐门禁在每次提交时机械守卫。</span>
        </p>
      </div>
      <div class="arch-panel">
        <svg class="arch-svg" viewBox="0 0 960 450" role="img" aria-label="BLEngine 4-Layer Architecture">
          <defs>
            <linearGradient id="engGrad" x1="0" y1="0" x2="1" y2="1">
              <stop offset="0%" stop-color="#0ea5e9" stop-opacity="0.24" />
              <stop offset="100%" stop-color="#14b8a6" stop-opacity="0.20" />
            </linearGradient>
            <marker id="arrow" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
              <path d="M 0 1 L 10 5 L 0 9 z" fill="#4f6b9f" />
            </marker>
          </defs>

          <!-- Surfaces -->
          <rect x="20" y="14" width="920" height="74" rx="12" fill="#0b1120" stroke="#1e2a45" />
          <text x="36" y="34" fill="#95a5c6" font-size="11" font-weight="600">APP SURFACES</text>
          <rect x="40" y="42" width="195" height="34" rx="7" fill="#131e36" stroke="#2f4470" />
          <text x="137" y="64" fill="#e6edf8" font-size="13" font-weight="600" text-anchor="middle">React Native (iOS / Android)</text>
          <rect x="265" y="42" width="195" height="34" rx="7" fill="#131e36" stroke="#2f4470" />
          <text x="362" y="64" fill="#e6edf8" font-size="13" font-weight="600" text-anchor="middle">Flutter (Android / iOS / macOS)</text>
          <rect x="490" y="42" width="195" height="34" rx="7" fill="#131e36" stroke="#2f4470" />
          <text x="587" y="64" fill="#e6edf8" font-size="13" font-weight="600" text-anchor="middle">Tauri 2 (macOS / iOS / Android)</text>
          <rect x="715" y="42" width="205" height="34" rx="7" fill="#131e36" stroke="#2f4470" />
          <text x="817" y="64" fill="#e6edf8" font-size="13" font-weight="600" text-anchor="middle">CLI &amp; Browser Dashboard</text>

          <!-- L3 -->
          <rect x="20" y="114" width="920" height="74" rx="12" fill="#0b1120" stroke="#1e2a45" />
          <text x="36" y="134" fill="#38bdf8" font-size="11" font-weight="700">L3 · DELIVERY &amp; TRANSPORT BOUNDARIES</text>
          <rect x="65" y="142" width="365" height="34" rx="7" fill="#131e36" stroke="#38bdf8" stroke-opacity="0.55" />
          <text x="247" y="164" fill="#e6edf8" font-size="13" font-weight="600" text-anchor="middle">crates/bleng-ffi (ubrn JSI + uniffi-dart dart:ffi)</text>
          <rect x="490" y="142" width="195" height="34" rx="7" fill="#131e36" stroke="#38bdf8" stroke-opacity="0.55" />
          <text x="587" y="164" fill="#e6edf8" font-size="13" font-weight="600" text-anchor="middle">tauri-plugin-bleng (ACL)</text>
          <rect x="715" y="142" width="205" height="34" rx="7" fill="#131e36" stroke="#38bdf8" stroke-opacity="0.55" />
          <text x="817" y="164" fill="#e6edf8" font-size="13" font-weight="600" text-anchor="middle">bleng-server + bleng-wire</text>

          <!-- L2 -->
          <rect x="20" y="214" width="920" height="72" rx="12" fill="url(#engGrad)" stroke="#2dd4bf" stroke-opacity="0.65" />
          <text x="36" y="235" fill="#2dd4bf" font-size="11" font-weight="700">L2 · UNIFIED ASYNC ENGINE &amp; SESSION AUTHORITY</text>
          <text x="480" y="263" fill="#ffffff" font-size="14" font-weight="700" text-anchor="middle">crates/bleng — Tokio Actor · Command Reservations · Bounded Pull Lanes · failure.rs · Resource-Zero Shutdown</text>

          <!-- L0 & L1 -->
          <rect x="20" y="312" width="430" height="122" rx="12" fill="#0b1120" stroke="#1e2a45" />
          <text x="36" y="334" fill="#38bdf8" font-size="11" font-weight="700">L0 · CANONICAL CONTRACT &amp; BACKEND KIT</text>
          <rect x="40" y="346" width="390" height="34" rx="7" fill="#131e36" stroke="#2f4470" />
          <text x="235" y="368" fill="#e6edf8" font-size="13" font-weight="600" text-anchor="middle">crates/bleng-core (BleBackend, BackendGate, DTOs)</text>
          <rect x="40" y="388" width="390" height="34" rx="7" fill="#131e36" stroke="#2f4470" />
          <text x="235" y="410" fill="#e6edf8" font-size="13" font-weight="600" text-anchor="middle">crates/bleng-backend-kit (Watchdog, Scan Predicates)</text>

          <rect x="470" y="312" width="470" height="122" rx="12" fill="#0b1120" stroke="#1e2a45" />
          <text x="486" y="334" fill="#2dd4bf" font-size="11" font-weight="700">L1 · PURE-RUST BLE BACKENDS</text>
          <rect x="486" y="348" width="140" height="72" rx="7" fill="#131e36" stroke="#2f4470" />
          <text x="556" y="378" fill="#e6edf8" font-size="13" font-weight="600" text-anchor="middle">backends/apple</text>
          <text x="556" y="399" fill="#95a5c6" font-size="11" text-anchor="middle">objc2 CoreBluetooth</text>
          <rect x="636" y="348" width="140" height="72" rx="7" fill="#131e36" stroke="#2f4470" />
          <text x="706" y="378" fill="#e6edf8" font-size="13" font-weight="600" text-anchor="middle">backends/android</text>
          <text x="706" y="399" fill="#95a5c6" font-size="11" text-anchor="middle">Rust + BlengSeam</text>
          <rect x="786" y="348" width="140" height="72" rx="7" fill="#131e36" stroke="#2f4470" />
          <text x="856" y="378" fill="#e6edf8" font-size="13" font-weight="600" text-anchor="middle">backends/in-memory</text>
          <text x="856" y="399" fill="#95a5c6" font-size="11" text-anchor="middle">Deterministic Sim</text>

          <!-- Arrows -->
          <line x1="137" y1="76" x2="200" y2="140" stroke="#4f6b9f" stroke-width="1.6" marker-end="url(#arrow)" />
          <line x1="362" y1="76" x2="300" y2="140" stroke="#4f6b9f" stroke-width="1.6" marker-end="url(#arrow)" />
          <line x1="587" y1="76" x2="587" y2="140" stroke="#4f6b9f" stroke-width="1.6" marker-end="url(#arrow)" />
          <line x1="817" y1="76" x2="817" y2="140" stroke="#4f6b9f" stroke-width="1.6" marker-end="url(#arrow)" />

          <line x1="247" y1="176" x2="350" y2="214" stroke="#4f6b9f" stroke-width="1.6" marker-end="url(#arrow)" />
          <line x1="587" y1="176" x2="540" y2="214" stroke="#4f6b9f" stroke-width="1.6" marker-end="url(#arrow)" />
          <line x1="817" y1="176" x2="700" y2="214" stroke="#4f6b9f" stroke-width="1.6" marker-end="url(#arrow)" />

          <line x1="340" y1="286" x2="260" y2="312" stroke="#4f6b9f" stroke-width="1.6" marker-end="url(#arrow)" />
          <line x1="470" y1="384" x2="434" y2="384" stroke="#4f6b9f" stroke-width="1.6" marker-end="url(#arrow)" />
        </svg>
      </div>
    </section>

    <section id="quickstart">
      <div class="section-head">
        <h2>
          <span class="i18n-en">Unified Quickstart Across 4 Surfaces</span>
          <span class="i18n-zh">四端一致的接入体验</span>
        </h2>
        <p>
          <span class="i18n-en">Same verbs (<code>beginScan</code>, <code>beginConnect</code>, <code>beginDiscoverGatt</code>, <code>beginSubscription</code>, <code>close</code>), typed byte views (<code>Uint8Array</code> / <code>Uint8List</code>), and identical error codes everywhere.</span>
          <span class="i18n-zh">四端共享完全相同的命令动词与同源 <code>domain / code</code> 错误分类树，跨技术栈零心智割裂。</span>
        </p>
      </div>

      <div class="tabs-header" role="tablist">
        <button class="tab-btn active" type="button" data-tab="rn">React Native</button>
        <button class="tab-btn" type="button" data-tab="flutter">Flutter</button>
        <button class="tab-btn" type="button" data-tab="tauri">Tauri 2</button>
        <button class="tab-btn" type="button" data-tab="cli">Desktop CLI / MCP</button>
      </div>

      <div id="tab-rn" class="tab-pane active">
        <div class="code-bar">
          <span><code>@blengine/react-native-bleng</code> (ubrn JSI · iOS &amp; Android)</span>
          <div class="code-links">
            <a href="{REPO_URL}/blob/main/integrations/react-native-bleng/API.md">API.md</a>
            <a href="{REPO_URL}/blob/main/integrations/react-native-bleng/API.zh.md">API.zh.md</a>
            <a href="{typedoc_href}">TypeDoc</a>
            <button class="copy-btn" type="button">Copy</button>
          </div>
        </div>
        <pre><code>{html.escape(RN_SNIPPET)}</code></pre>
      </div>

      <div id="tab-flutter" class="tab-pane">
        <div class="code-bar">
          <span><code>flutter_bleng</code> (dart:ffi · Android, iOS &amp; macOS)</span>
          <div class="code-links">
            <a href="{REPO_URL}/blob/main/integrations/flutter-bleng/API.md">API.md</a>
            <a href="{REPO_URL}/blob/main/integrations/flutter-bleng/API.zh.md">API.zh.md</a>
            <a href="{REPO_URL}/tree/main/examples/flutter-bleng-quickstart">Quickstart</a>
            <button class="copy-btn" type="button">Copy</button>
          </div>
        </div>
        <pre><code>{html.escape(FLUTTER_SNIPPET)}</code></pre>
      </div>

      <div id="tab-tauri" class="tab-pane">
        <div class="code-bar">
          <span><code>@blengine/tauri-bleng</code> + <code>tauri-plugin-bleng</code> (macOS, iOS &amp; Android)</span>
          <div class="code-links">
            <a href="{REPO_URL}/blob/main/integrations/tauri-plugin-bleng/API.md">API.md</a>
            <a href="{REPO_URL}/blob/main/integrations/tauri-plugin-bleng/API.zh.md">API.zh.md</a>
            <a href="{REPO_URL}/tree/main/examples/tauri-quickstart">Quickstart</a>
            <button class="copy-btn" type="button">Copy</button>
          </div>
        </div>
        <pre><code>{html.escape(TAURI_SNIPPET)}</code></pre>
      </div>

      <div id="tab-cli" class="tab-pane">
        <div class="code-bar">
          <span><code>bleng-desktop</code> (MCP / UDS / stdio / Loopback HTTP+WebSocket Dashboard)</span>
          <div class="code-links">
            <a href="{REPO_URL}/blob/main/apps/bleng-cli/README.md">README.md</a>
            <a href="{REPO_URL}/blob/main/apps/bleng-cli/README.zh-CN.md">README.zh-CN.md</a>
            <a href="{REPO_URL}/tree/main/examples/mcp">MCP quickstart</a>
            <a href="{REPO_URL}/tree/main/examples/mcp/deepseek-harness">DSH</a>
            <a href="{REPO_URL}/tree/main/examples/mcp/zed">Zed</a>
            <button class="copy-btn" type="button">Copy</button>
          </div>
        </div>
        <pre><code>{html.escape(CLI_SNIPPET)}</code></pre>
      </div>
    </section>

    <section id="capabilities">
      <div class="section-head">
        <h2>
          <span class="i18n-en">Platform Capability Matrix</span>
          <span class="i18n-zh">跨平台蓝牙能力支持矩阵</span>
        </h2>
        <p>
          <span class="i18n-en">Unsupported OS operations never hang or fake success—they settle deterministically with a typed <code>not_supported</code> failure code.</span>
          <span class="i18n-zh">操作系统未开放的能力绝不伪造成功或静默挂起，统一返回类型化的 <code>not_supported</code> 错误码。</span>
        </p>
      </div>
      <div class="table-wrap">
        <table>
          <thead>
            <tr>
              <th><span class="i18n-en">Capability</span><span class="i18n-zh">蓝牙能力项</span></th>
              <th>Apple (iOS &amp; macOS <code>objc2</code>)</th>
              <th>Android (API 31+ <code>BlengSeam</code>)</th>
              <th><code>in-memory</code> Simulator</th>
            </tr>
          </thead>
          <tbody>
            <tr>
              <td><span class="i18n-en">Adapter Snapshot &amp; Live Observation</span><span class="i18n-zh">适配器快照与实时状态/权限流</span></td>
              <td class="badge-ok">✓ Supported</td>
              <td class="badge-ok">✓ Supported</td>
              <td class="badge-ok">✓ Simulated</td>
            </tr>
            <tr>
              <td><span class="i18n-en">Filtered Scan &amp; Bounded Pull Cursor</span><span class="i18n-zh">条件过滤扫描与有界拉取游标</span></td>
              <td class="badge-ok">✓ Supported</td>
              <td class="badge-ok">✓ Supported (5/30s guard)</td>
              <td class="badge-ok">✓ Simulated</td>
            </tr>
            <tr>
              <td><span class="i18n-en">Direct Connect, Disconnect &amp; Retained <code>awaitEnd</code></span><span class="i18n-zh">单次直连、主动断链与保留型断链归因</span></td>
              <td class="badge-ok">✓ Supported</td>
              <td class="badge-ok">✓ Supported</td>
              <td class="badge-ok">✓ Simulated</td>
            </tr>
            <tr>
              <td><span class="i18n-en">Standing Auto-Connect</span><span class="i18n-zh">常驻等待重连（<code>autoConnect</code>）</span></td>
              <td class="badge-ok">✓ Supported</td>
              <td class="badge-ok">✓ Supported</td>
              <td class="badge-na">not_supported</td>
            </tr>
            <tr>
              <td><span class="i18n-en">GATT Discovery, Read/Write &amp; Subscriptions</span><span class="i18n-zh">GATT 拓扑发现、特征/描述符读写与通知/指示订阅</span></td>
              <td class="badge-ok">✓ Supported</td>
              <td class="badge-ok">✓ Supported</td>
              <td class="badge-ok">✓ Simulated</td>
            </tr>
            <tr>
              <td><span class="i18n-en">Connected RSSI &amp; MTU Query</span><span class="i18n-zh">已连接 RSSI 读取与当前 MTU 查询</span></td>
              <td class="badge-ok">✓ Supported</td>
              <td class="badge-ok">✓ Supported</td>
              <td class="badge-ok">✓ Simulated</td>
            </tr>
            <tr>
              <td><span class="i18n-en">Active MTU Request, Priority &amp; Cache Refresh</span><span class="i18n-zh">主动协商 MTU、连接优先级与 GATT 缓存刷新</span></td>
              <td class="badge-na">not_supported</td>
              <td class="badge-ok">✓ Supported</td>
              <td class="badge-ok">✓ Simulated</td>
            </tr>
            <tr>
              <td><span class="i18n-en">Programmatic Bond / RemoveBond</span><span class="i18n-zh">编程触发系统配对与解绑</span></td>
              <td class="badge-na">not_supported</td>
              <td class="badge-ok">✓ Supported</td>
              <td class="badge-ok">✓ Simulated</td>
            </tr>
            <tr>
              <td><span class="i18n-en">Connected / Bonded Inventory &amp; Scan-Free Adopt</span><span class="i18n-zh">系统设备清点与免扫描句柄认领（<code>adopt*</code>）</span></td>
              <td class="badge-ok">✓ Connected + UUID</td>
              <td class="badge-ok">✓ Connected + Bonded + MAC</td>
              <td class="badge-ok">✓ Simulated</td>
            </tr>
            <tr>
              <td><span class="i18n-en">State Restoration / Companion Presence</span><span class="i18n-zh">后台状态恢复 / 伴随设备在场通知</span></td>
              <td class="badge-ok">✓ iOS bluetooth-central</td>
              <td class="badge-ok">✓ CompanionDeviceService</td>
              <td class="badge-na">not_supported</td>
            </tr>
          </tbody>
        </table>
      </div>
    </section>

    <section id="releases">
      <div class="section-head">
        <h2>
          <span class="i18n-en">{release_title}</span>
          <span class="i18n-zh">{release_title_zh}</span>
        </h2>
        <p>
          <span class="i18n-en">Choose your integration below. See the <a href="{REPO_URL}/releases/tag/v{esc_ver}">published v{esc_ver} files</a> for exact filenames, <code>release.json</code> and <code>SHA256SUMS</code>.</span>
          <span class="i18n-zh">按接入方式选择所需归档。已发布版本的实际文件名、<code>release.json</code> 和 <code>SHA256SUMS</code> 见 <a href="{REPO_URL}/releases/tag/v{esc_ver}">v{esc_ver} 下载页</a>。</span>
        </p>
      </div>
      <div class="release-grid">
        {release_cards}
      </div>
    </section>
  </main>

  <footer>
    <div class="container">
      <p>
        BLEngine v{esc_ver} · MIT License ·
        <a href="{REPO_URL}">GitHub Repository</a> ·
        <a href="{REPO_URL}/releases">Releases</a> ·
        <a href="{REPO_URL}/blob/main/docs/README.md">Documentation</a> ·
        <a href="{REPO_URL}/blob/main/docs/README.zh-CN.md">中文文档中心</a>
      </p>
    </div>
  </footer>
</body>
</html>
"""


def _reject_unsafe_path(path: Path, *, label: str, root: Path) -> None:
    if ".." in path.parts:
        raise ValueError(f"refusing path with '..' traversal for {label}: {path}")
    if path.is_symlink():
        raise ValueError(f"refusing to use symlink for {label}: {path}")
    # Walk ancestors upward until reaching a trusted system/workspace base (e.g., macOS
    # `/var -> /private/var` above `tempfile.gettempdir()`), failing closed on any symlinked
    # parent directory inside the workspace or caller scratch tree.
    stop_roots = {
        Path(root),
        Path(root).resolve(strict=False),
        Path.cwd(),
        Path.cwd().resolve(strict=False),
        Path(tempfile.gettempdir()),
        Path(tempfile.gettempdir()).resolve(strict=False),
        Path("/tmp"),
        Path("/var"),
    }
    for ancestor in path.parents:
        if ancestor in stop_roots or ancestor == ancestor.parent:
            break
        if ancestor.is_symlink():
            raise ValueError(
                f"refusing to traverse symlinked parent {ancestor} for {label}: {path}"
            )


def _validate_typedoc_tree(directory: Path) -> None:
    """Verify `typedoc_dir` contains only regular files and real subdirectories (no symlinks)."""
    try:
        entries = list(directory.iterdir())
    except OSError as error:
        raise ValueError(f"cannot read typedoc_dir {directory}: {error}") from error
    for entry in entries:
        try:
            mode = entry.lstat().st_mode
        except OSError as error:
            raise ValueError(
                f"cannot inspect typedoc_dir entry {entry}: {error}"
            ) from error
        if stat.S_ISLNK(mode):
            raise ValueError(f"refusing symlink inside typedoc_dir: {entry}")
        if stat.S_ISDIR(mode):
            _validate_typedoc_tree(entry)
        elif not stat.S_ISREG(mode):
            raise ValueError(f"refusing unsupported entry inside typedoc_dir: {entry}")


def build_site(
    out_dir: Path = DEFAULT_OUT,
    *,
    typedoc_dir: Path | None = DEFAULT_TYPEDOC,
    root: Path = PROJECT_ROOT,
) -> Path:
    """Render the static GitHub Pages bundle into `out_dir`."""
    version = read_version(root)
    out_dir = Path(out_dir)
    if not out_dir.parts:
        raise ValueError(f"refusing current working directory as out_dir: {out_dir}")
    _reject_unsafe_path(out_dir, label="out_dir", root=root)
    resolved_out = out_dir.resolve(strict=False)
    resolved_root = Path(root).resolve(strict=False)
    resolved_cwd = Path.cwd().resolve(strict=False)
    if (
        resolved_out == resolved_out.parent
        or resolved_out == resolved_root
        or resolved_out in resolved_root.parents
        or resolved_out == resolved_cwd
        or resolved_out in resolved_cwd.parents
    ):
        raise ValueError(f"refusing to overwrite protected directory: {out_dir}")
    has_typedoc = False
    typedoc_path: Path | None = None
    if typedoc_dir is not None:
        typedoc_path = Path(typedoc_dir)
        _reject_unsafe_path(typedoc_path, label="typedoc_dir", root=root)
        resolved_typedoc = typedoc_path.resolve(strict=False)
        if resolved_typedoc == resolved_out or resolved_out in resolved_typedoc.parents:
            raise ValueError(
                f"typedoc_dir {typedoc_dir} must not live inside out_dir {out_dir}"
            )
        if resolved_typedoc in resolved_out.parents:
            raise ValueError(
                f"out_dir {out_dir} must not live inside typedoc_dir {typedoc_dir}"
            )
        if typedoc_path.is_dir():
            _validate_typedoc_tree(typedoc_path)
            has_typedoc = True
    if out_dir.exists():
        shutil.rmtree(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    if has_typedoc:
        assert typedoc_path is not None
        shutil.copytree(typedoc_path, out_dir / "api" / "react-native")

    (out_dir / ".nojekyll").write_text("", encoding="utf-8", newline="\n")
    (out_dir / "styles.css").write_text(STYLES_CSS, encoding="utf-8", newline="\n")
    (out_dir / "app.js").write_text(APP_JS, encoding="utf-8", newline="\n")
    (out_dir / "index.html").write_text(
        render_index_html(version, has_typedoc=has_typedoc),
        encoding="utf-8",
        newline="\n",
    )
    return out_dir


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--out",
        type=Path,
        default=DEFAULT_OUT,
        help="Output directory for the generated GitHub Pages bundle",
    )
    parser.add_argument(
        "--typedoc-dir",
        type=Path,
        default=DEFAULT_TYPEDOC,
        help="Optional generated React Native TypeDoc directory to mount at /api/react-native/",
    )
    args = parser.parse_args(argv)
    built = build_site(args.out, typedoc_dir=args.typedoc_dir)
    print(f"pages_site={built} version={read_version()}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
