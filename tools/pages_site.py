"""Generate the bilingual (English / Simplified Chinese) GitHub Pages site for BLEngine.

Produces a zero-external-CDN static site under `.work/pages-site/` (default) and optionally mounts
the generated React Native TypeDoc site under `<out>/api/react-native/`. All source comments remain
English while the rendered homepage provides an instant client-side EN / zh-CN toggle.
"""

from __future__ import annotations

import argparse
import html
import shutil
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_OUT = PROJECT_ROOT / ".work" / "pages-site"
DEFAULT_TYPEDOC = PROJECT_ROOT / "integrations" / "react-native-bleng" / "site" / "api"
REPO_URL = "https://github.com/VIDLG/blengine"


def read_version(root: Path = PROJECT_ROOT) -> str:
    return (root / "VERSION").read_text(encoding="utf-8").strip()


STYLES_CSS = """\
:root {
  --bg: #070b14;
  --bg-elev: #0d1322;
  --bg-card: #11192c;
  --bg-code: #090e1a;
  --border: #1e2a45;
  --border-hi: #2f4470;
  --text: #e6edf8;
  --muted: #95a5c6;
  --accent: #38bdf8;
  --accent-2: #2dd4bf;
  --accent-glow: rgba(56, 189, 248, 0.16);
  --ok: #34d399;
  --warn: #fbbf24;
  --font-sans: -apple-system, BlinkMacSystemFont, "Segoe UI", Inter, "PingFang SC",
    "Hiragino Sans GB", "Microsoft YaHei", sans-serif;
  --font-mono: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
}

* {
  box-sizing: border-box;
}

html {
  scroll-behavior: smooth;
}

body {
  margin: 0;
  background:
    radial-gradient(900px 420px at 50% -80px, rgba(56, 189, 248, 0.15), transparent 70%),
    var(--bg);
  color: var(--text);
  font-family: var(--font-sans);
  line-height: 1.6;
  -webkit-font-smoothing: antialiased;
}

[data-lang="zh"] .i18n-en {
  display: none !important;
}

[data-lang="en"] .i18n-zh {
  display: none !important;
}

a {
  color: var(--accent);
  text-decoration: none;
}

a:hover {
  text-decoration: underline;
}

.container {
  max-width: 1160px;
  margin: 0 auto;
  padding: 0 24px;
}

.navbar {
  position: sticky;
  top: 0;
  z-index: 40;
  backdrop-filter: blur(14px);
  background: rgba(7, 11, 20, 0.84);
  border-bottom: 1px solid var(--border);
}

.navbar-inner {
  display: flex;
  align-items: center;
  justify-content: space-between;
  height: 64px;
  gap: 16px;
}

.brand {
  display: flex;
  align-items: center;
  gap: 10px;
  font-weight: 700;
  font-size: 1.12rem;
  color: var(--text);
  text-decoration: none !important;
}

.brand-mark {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 30px;
  height: 30px;
  border-radius: 8px;
  background: linear-gradient(135deg, var(--accent), var(--accent-2));
  color: #04101d;
  font-weight: 800;
  font-size: 0.95rem;
}

.version-pill {
  font-family: var(--font-mono);
  font-size: 0.76rem;
  padding: 2px 8px;
  border-radius: 999px;
  background: rgba(56, 189, 248, 0.12);
  border: 1px solid rgba(56, 189, 248, 0.35);
  color: var(--accent);
}

.nav-links {
  display: flex;
  align-items: center;
  gap: 20px;
  font-size: 0.92rem;
}

.nav-links a {
  color: var(--muted);
}

.nav-links a:hover {
  color: var(--text);
  text-decoration: none;
}

.lang-btn {
  cursor: pointer;
  background: var(--bg-card);
  color: var(--text);
  border: 1px solid var(--border-hi);
  border-radius: 8px;
  padding: 6px 12px;
  font-size: 0.84rem;
  font-weight: 600;
  transition: border-color 0.15s ease, background 0.15s ease;
}

.lang-btn:hover {
  border-color: var(--accent);
  background: #16223c;
}

.hero {
  padding: 76px 0 52px;
  text-align: center;
}

.eyebrow {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 5px 14px;
  border-radius: 999px;
  background: var(--bg-card);
  border: 1px solid var(--border-hi);
  color: var(--accent-2);
  font-size: 0.84rem;
  font-weight: 600;
  margin-bottom: 20px;
}

.hero h1 {
  margin: 0 auto 18px;
  max-width: 880px;
  font-size: clamp(2rem, 4.4vw, 3.25rem);
  line-height: 1.18;
  letter-spacing: -0.02em;
}

.hero p.lead {
  margin: 0 auto 30px;
  max-width: 760px;
  color: var(--muted);
  font-size: 1.08rem;
}

.cta-row {
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: 12px;
  margin-bottom: 36px;
}

.btn {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 11px 20px;
  border-radius: 10px;
  font-weight: 600;
  font-size: 0.95rem;
  text-decoration: none !important;
  transition: transform 0.12s ease, border-color 0.15s ease;
}

.btn:hover {
  transform: translateY(-1px);
}

.btn-primary {
  background: linear-gradient(135deg, var(--accent), var(--accent-2));
  color: #04101d;
}

.btn-secondary {
  background: var(--bg-card);
  color: var(--text);
  border: 1px solid var(--border-hi);
}

.btn-secondary:hover {
  border-color: var(--accent);
}

.pillars {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(230px, 1fr));
  gap: 16px;
  margin-top: 16px;
  text-align: left;
}

.card {
  background: var(--bg-card);
  border: 1px solid var(--border);
  border-radius: 14px;
  padding: 20px;
}

.card h3 {
  margin: 0 0 8px;
  font-size: 1.02rem;
  color: var(--text);
}

.card p {
  margin: 0;
  font-size: 0.9rem;
  color: var(--muted);
}

section {
  padding: 44px 0;
  border-top: 1px solid var(--border);
}

.section-head {
  margin-bottom: 24px;
}

.section-head h2 {
  margin: 0 0 8px;
  font-size: 1.65rem;
}

.section-head p {
  margin: 0;
  color: var(--muted);
}

.arch-panel {
  background: var(--bg-elev);
  border: 1px solid var(--border);
  border-radius: 16px;
  padding: 24px;
  overflow-x: auto;
}

.arch-svg {
  display: block;
  width: 100%;
  max-width: 980px;
  margin: 0 auto;
  height: auto;
}

.tabs-header {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-bottom: 14px;
}

.tab-btn {
  cursor: pointer;
  background: var(--bg-elev);
  color: var(--muted);
  border: 1px solid var(--border);
  border-radius: 9px;
  padding: 8px 16px;
  font-size: 0.9rem;
  font-weight: 600;
}

.tab-btn.active {
  background: var(--accent-glow);
  color: var(--accent);
  border-color: var(--accent);
}

.tab-pane {
  display: none;
  background: var(--bg-code);
  border: 1px solid var(--border);
  border-radius: 14px;
  overflow: hidden;
}

.tab-pane.active {
  display: block;
}

.code-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 10px 16px;
  background: var(--bg-elev);
  border-bottom: 1px solid var(--border);
  font-size: 0.85rem;
  color: var(--muted);
}

.code-links {
  display: flex;
  align-items: center;
  gap: 14px;
}

.copy-btn {
  cursor: pointer;
  background: var(--bg-card);
  color: var(--text);
  border: 1px solid var(--border-hi);
  border-radius: 6px;
  padding: 4px 10px;
  font-size: 0.8rem;
}

pre {
  margin: 0;
  padding: 18px;
  overflow-x: auto;
  font-family: var(--font-mono);
  font-size: 0.86rem;
  line-height: 1.55;
  color: #dbeafe;
}

code {
  font-family: var(--font-mono);
}

.table-wrap {
  overflow-x: auto;
  border: 1px solid var(--border);
  border-radius: 14px;
  background: var(--bg-elev);
}

table {
  width: 100%;
  border-collapse: collapse;
  font-size: 0.9rem;
}

th,
td {
  padding: 12px 16px;
  text-align: left;
  border-bottom: 1px solid var(--border);
}

th {
  background: var(--bg-card);
  color: var(--text);
  font-weight: 600;
}

tr:last-child td {
  border-bottom: none;
}

.badge-ok {
  color: var(--ok);
  font-weight: 600;
}

.badge-na {
  color: var(--warn);
  font-family: var(--font-mono);
  font-size: 0.82rem;
}

.release-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
  gap: 14px;
}

.release-item {
  background: var(--bg-card);
  border: 1px solid var(--border);
  border-radius: 12px;
  padding: 16px;
}

.release-item code {
  color: var(--accent-2);
  font-size: 0.84rem;
  word-break: break-all;
}

.release-item p {
  margin: 8px 0 0;
  font-size: 0.86rem;
  color: var(--muted);
}

footer {
  border-top: 1px solid var(--border);
  padding: 32px 0 48px;
  color: var(--muted);
  font-size: 0.88rem;
  text-align: center;
}

@media (max-width: 720px) {
  .nav-links a.hide-mobile {
    display: none;
  }
}
"""

APP_JS = """\
(function () {
  var root = document.documentElement;
  var saved = null;
  try {
    saved = localStorage.getItem("blengine_lang");
  } catch (_) {}
  var initial = saved || ((navigator.language || "").toLowerCase().indexOf("zh") === 0 ? "zh" : "en");

  function setLang(lang) {
    root.setAttribute("data-lang", lang);
    root.setAttribute("lang", lang === "zh" ? "zh-CN" : "en");
    var btn = document.getElementById("lang-toggle");
    if (btn) {
      btn.textContent = lang === "zh" ? "English" : "简体中文";
    }
    try {
      localStorage.setItem("blengine_lang", lang);
    } catch (_) {}
  }

  setLang(initial);

  document.addEventListener("DOMContentLoaded", function () {
    setLang(root.getAttribute("data-lang") || initial);

    var toggle = document.getElementById("lang-toggle");
    if (toggle) {
      toggle.addEventListener("click", function () {
        var next = root.getAttribute("data-lang") === "zh" ? "en" : "zh";
        setLang(next);
      });
    }

    var tabButtons = document.querySelectorAll(".tab-btn");
    var tabPanes = document.querySelectorAll(".tab-pane");
    tabButtons.forEach(function (btn) {
      btn.addEventListener("click", function () {
        var target = btn.getAttribute("data-tab");
        tabButtons.forEach(function (b) {
          b.classList.toggle("active", b === btn);
        });
        tabPanes.forEach(function (pane) {
          pane.classList.toggle("active", pane.id === "tab-" + target);
        });
      });
    });

    document.querySelectorAll(".copy-btn").forEach(function (btn) {
      btn.addEventListener("click", function () {
        var pane = btn.closest(".tab-pane");
        var code = pane ? pane.querySelector("pre code") : null;
        if (!code || !navigator.clipboard) return;
        navigator.clipboard.writeText(code.textContent || "").then(function () {
          var prev = btn.textContent;
          btn.textContent = root.getAttribute("data-lang") === "zh" ? "已复制" : "Copied";
          setTimeout(function () {
            btn.textContent = prev;
          }, 1400);
        });
      });
    });
  });
})();
"""

RN_SNIPPET = """\
import { createBlengCentral, requireAccepted, requireOutcome, run } from '@blengine/react-native-bleng'

const central = createBlengCentral()
const { snapshot } = requireOutcome(await central.initialize())

const scan = requireAccepted(central.beginScan({ serviceUuids: ['180d'] }))
await run(scan.waitUntilStarted, 5_000)
const event = await scan.nextEvent(10_000)
await run(scan.beginStop(), 5_000)

if ('advertisement' in event) {
  const { connection } = await run(event.advertisement.peripheral.beginConnect(), 10_000)
  const { session } = await run(connection.beginDiscoverGatt(), 10_000)
  const ch = session.services()[0].characteristics()[0]
  const { value } = await run(ch.beginRead(), 5_000) // Uint8Array
  await run(connection.beginDisconnect(), 5_000)
}
await central.close()"""

FLUTTER_SNIPPET = """\
import 'package:flutter_bleng/flutter_bleng.dart';

final central = await createBlengCentral();
try {
  final scan = central.beginScan(const BlengScanOptions(serviceUuids: ['180d']));
  await scan.waitUntilStarted(const Duration(seconds: 5));
  final event = await scan.nextEvent(const Duration(seconds: 10));
  await scan.beginStop().wait(const Duration(seconds: 5));

  if (event is BlengScanAdvertisement) {
    final conn = await event.peripheral.beginConnect().wait(const Duration(seconds: 10));
    final gatt = await conn.beginDiscoverGatt().wait(const Duration(seconds: 10));
    final ch = gatt.services.first.characteristics.first;
    final bytes = await ch.beginRead().wait(const Duration(seconds: 5)); // Uint8List
    await conn.beginDisconnect().wait(const Duration(seconds: 5));
  }
} on BlengOperationException catch (error) {
  // Branch strictly on error.failure.code, never on error.failure.message
} finally {
  await central.close();
}"""

TAURI_SNIPPET = """\
import * as bleng from '@blengine/tauri-bleng'

const start = await bleng.initialize()
const scan = await bleng.beginScan({ filters: { services: ['180d'] } })
await scan.waitUntilStarted(5_000)
const event = await scan.nextEvent(10_000)
await bleng.run(await scan.beginStop(), { timeoutMs: 5_000 })

if (event.kind === 'advertisement') {
  const { connection } = await bleng.run(await bleng.beginConnect(event.peripheral), { timeoutMs: 10_000 })
  const gatt = await bleng.run(await bleng.beginDiscoverGatt(connection), { timeoutMs: 10_000 })
  const where = {
    connection,
    session: gatt.session,
    characteristic: gatt.services[0].characteristics[0].id,
  }
  const bytes = await bleng.run(await bleng.beginReadCharacteristic(where), { timeoutMs: 5_000 }) // Uint8Array
  await bleng.run(await bleng.beginDisconnect(connection), { timeoutMs: 5_000 })
}
await bleng.close()"""

CLI_SNIPPET = """\
# One-shot macOS CoreBluetooth scan & GATT inspection
pixi run just desktop::apple-build
.work/cargo-target/apple/debug/bleng-desktop discover --timeout 5
.work/cargo-target/apple/debug/bleng-desktop gatt --name BleHubMultiRfV2DKA

# Start multi-client local daemon (Unix domain socket + loopback Web Dashboard)
.work/cargo-target/apple/debug/bleng-desktop serve --backend apple --http 127.0.0.1:7654"""


def render_index_html(version: str, *, has_typedoc: bool) -> str:
    esc_ver = html.escape(version)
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
            <span class="i18n-en">Single audited <code>BlengFfi</code> XCFramework and <code>dev.blengine:bleng</code> AAR (28/28 R8 JNI verified) shared by React Native and Flutter.</span>
            <span class="i18n-zh">单一受审 <code>BlengFfi</code> XCFramework 与 <code>dev.blengine:bleng</code> AAR（通过 R8 28/28 JNI 混淆审计），接入方无需安装 Rust。</span>
          </p>
        </div>
        <div class="card">
          <h3>
            <span class="i18n-en">18-Scene Hardware RF Suite</span>
            <span class="i18n-zh">18 场景真机射频门禁</span>
          </h3>
          <p>
            <span class="i18n-en">Verified in-process across Android &amp; iPhone against standalone nRF52840 Multifunction Fault v2 + BTP hardware fixtures.</span>
            <span class="i18n-zh">通过进程内原子文件 IPC 驱动 Android 与 iPhone 真机对接 nRF52840 v2 BTP 故障注入固件，覆盖断链恢复与 ATT 拒绝。</span>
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
          <text x="587" y="164" fill="#e6edf8" font-size="13" font-weight="600" text-anchor="middle">tauri-plugin-bleng (41 ACLs)</text>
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
        <button class="tab-btn" type="button" data-tab="cli">Desktop CLI / Daemon</button>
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
          <span><code>bleng-desktop</code> (UDS / stdio / Loopback HTTP+WebSocket Dashboard)</span>
          <div class="code-links">
            <a href="{REPO_URL}/blob/main/examples/desktop/README.md">README.md</a>
            <a href="{REPO_URL}/blob/main/examples/desktop/README.zh-CN.md">README.zh-CN.md</a>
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
          <span class="i18n-en">GitHub Release Deliverables (<code>v{esc_ver}</code>)</span>
          <span class="i18n-zh">GitHub Release 标准发布产物（<code>v{esc_ver}</code>）</span>
        </h2>
        <p>
          <span class="i18n-en">Built, audited, and published by GitHub Actions CI with deterministic archives and <code>SHA256SUMS</code> verification.</span>
          <span class="i18n-zh">由 GitHub Actions CI 自动构建、符号审计并发布到 GitHub Releases 页面，附带确定性归档与 <code>SHA256SUMS</code> 校验清单。</span>
        </p>
      </div>
      <div class="release-grid">
        <div class="release-item">
          <code>blengine-react-native-bleng-{esc_ver}.tgz</code>
          <p><span class="i18n-en">React Native JSI package (TS facade, generated C++ JSI glue, CocoaPods &amp; SwiftPM manifests).</span><span class="i18n-zh">React Native JSI 跨平台包（含 TS 门面、C++ JSI 绑定、Podspec 与 SwiftPM 清单）。</span></p>
        </div>
        <div class="release-item">
          <code>flutter_bleng-{esc_ver}.tar.gz</code>
          <p><span class="i18n-en">Flutter FFI plugin archive (Dart facade, <code>uniffi-dart</code> bindings, Native Assets hook &amp; lifecycle plugins).</span><span class="i18n-zh">Flutter FFI 插件发布包（含 Dart 类型化门面、<code>dart:ffi</code> 生成绑定与三端原生生命周期插件）。</span></p>
        </div>
        <div class="release-item">
          <code>blengine-tauri-bleng-{esc_ver}.tgz</code>
          <p><span class="i18n-en">Tauri 2 guest TypeScript package paired with <code>blengine-bleng-core-{esc_ver}.tgz</code>.</span><span class="i18n-zh">Tauri 2 前端 TypeScript 包（配合共享模型包 <code>blengine-bleng-core-{esc_ver}.tgz</code>）。</span></p>
        </div>
        <div class="release-item">
          <code>bleng-android-{esc_ver}-maven.tar.gz</code>
          <p><span class="i18n-en">Prebuilt local Maven repository shipping audited <code>dev.blengine:bleng:{esc_ver}</code> AAR (arm64-v8a + x86_64).</span><span class="i18n-zh">预编译 Android 本地 Maven 仓库，内含经单镜像 ELF 审计的 <code>dev.blengine:bleng:{esc_ver}</code> AAR。</span></p>
        </div>
        <div class="release-item">
          <code>bleng-apple-{esc_ver}-pods.tar.gz</code>
          <p><span class="i18n-en">Prebuilt Apple CocoaPods &amp; SwiftPM tree shipping <code>BlengFfi</code> and iOS + Simulator slices.</span><span class="i18n-zh">预编译 Apple CocoaPods / SwiftPM 目录树（含真机与模拟器架构切片）。</span></p>
        </div>
        <div class="release-item">
          <code>BlengFfiNative-{esc_ver}.xcframework.zip</code>
          <p><span class="i18n-en">Deterministic SwiftPM <code>.binaryTarget</code> archive with verified SHA-256 checksum in <code>release.json</code>.</span><span class="i18n-zh">供 SwiftPM 远程二进制依赖直接引用的确定性 XCFramework 压缩包。</span></p>
        </div>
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


def build_site(
    out_dir: Path = DEFAULT_OUT,
    *,
    typedoc_dir: Path | None = DEFAULT_TYPEDOC,
    root: Path = PROJECT_ROOT,
) -> Path:
    """Render the static GitHub Pages bundle into `out_dir`."""
    version = read_version(root)
    out_dir = Path(out_dir)
    if out_dir.exists():
        shutil.rmtree(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    has_typedoc = typedoc_dir is not None and Path(typedoc_dir).is_dir()
    if has_typedoc:
        assert typedoc_dir is not None
        shutil.copytree(typedoc_dir, out_dir / "api" / "react-native")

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
