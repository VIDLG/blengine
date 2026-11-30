import { defineConfig } from "@playwright/test";

/**
 * Real-browser end-to-end tests for the desktop lane.
 *
 * This consumer owns the **daemon** lane's complete test: it starts the real `bleng-desktop
 * serve` binary (fake backend), points a real Chrome at the URL the daemon prints, and drives
 * the shared dashboard over WebSocket exactly as a person would.
 *
 * The Tauri lanes are the other two consumers (`tests/consumers/tauri-bleng` for the in-process
 * window, `tests/consumers/react-native-bleng` for the RN App); a WKWebView exposes no
 * WebDriver/CDP endpoint, which is why that half is driven by scene plans instead.
 *
 * Chrome is taken from the system installation (`channel: "chrome"`), so the suite needs no
 * browser download and no `playwright install`.
 */
export default defineConfig({
  testDir: "e2e",
  // `.e2e.ts`, not `.spec.ts`: the dashboard's Vitest default include would otherwise claim these
  // files if they ever live under its directory.
  testMatch: /.*\.e2e\.ts$/,
  // One daemon carries one scan owner; parallel workers would contend for it.
  fullyParallel: false,
  workers: 1,
  forbidOnly: Boolean(process.env.CI),
  retries: 0,
  reporter: [["list"]],
  timeout: 30_000,
  use: {
    channel: "chrome",
    headless: true,
    trace: "off",
    video: "off",
    screenshot: "only-on-failure",
  },
});
