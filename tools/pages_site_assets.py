"""Static CSS, client-side script, and quickstart snippets for `tools.pages_site`."""

from __future__ import annotations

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
      var resetTimer = null;
      if (!btn.getAttribute("data-label")) {
        btn.setAttribute("data-label", btn.textContent || "Copy");
      }
      btn.addEventListener("click", function () {
        var pane = btn.closest(".tab-pane");
        var code = pane ? pane.querySelector("pre code") : null;
        if (!code || !navigator.clipboard) return;
        navigator.clipboard.writeText(code.textContent || "").then(function () {
          var original = btn.getAttribute("data-label") || "Copy";
          btn.textContent = root.getAttribute("data-lang") === "zh" ? "已复制" : "Copied";
          if (resetTimer !== null) clearTimeout(resetTimer);
          resetTimer = setTimeout(function () {
            btn.textContent = original;
            resetTimer = null;
          }, 1400);
        });
      });
    });
  });
})();
"""

RN_SNIPPET = """\
import { createBlengCentral } from '@blengine/react-native-bleng'

const central = createBlengCentral()
const snapshot = await central.initialize()

const scan = central.beginScan({ serviceUuids: ['180d'] })
await scan.waitUntilStarted(5_000)
const event = await scan.nextEvent(10_000)
await scan.beginStop().wait(5_000)

if (event.kind === 'advertisement') {
  const conn = await event.advertisement.peripheral.beginConnect().wait(10_000)
  const session = await conn.beginDiscoverGatt().wait(10_000)
  const ch = session.services[0].characteristics[0]
  const value = await ch.beginRead().wait(5_000) // Uint8Array
  await conn.beginDisconnect().wait(5_000)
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
# One macOS arm64 executable. Configure the MCP client to launch ONE command:
bleng-desktop mcp --backend apple                # Start with ble_info (no I/O)
bleng-desktop mcp --backend apple --allow-scan   # Passive scans only, no links
bleng-desktop mcp --backend fake                 # Explicit offline demo

# Separate offline CLI and browser Dashboard examples:
bleng-desktop doctor --backend fake --json
bleng-desktop serve --backend fake --http 127.0.0.1:7654"""
