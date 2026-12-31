import { expect, test } from "@playwright/test";

import { startDaemon, type Daemon } from "./daemon";

/**
 * The desktop lane in a real browser against a real daemon (fake backend).
 *
 * This is the desktop **consumer**: it starts the published `bleng-desktop serve` binary, opens
 * the URL the daemon prints, and drives the shared dashboard over WebSocket exactly as a person
 * would. It covers what the Rust lanes cannot — the browser carrier's page, the React tree
 * rendering frames, and real clicks producing real requests.
 *
 * The Tauri window is deliberately out of scope here: WKWebView exposes no WebDriver/CDP, so
 * that half is covered by `tests/consumers/tauri-bleng` (fingerprint + in-process scene plans).
 */

let daemon: Daemon;

test.beforeEach(async () => {
  daemon = await startDaemon();
});

test.afterEach(async () => {
  await daemon.stop();
});

test("hello renders the host, the adapter and a scan result", async ({ page }) => {
  await page.goto(daemon.url);

  await expect(page.getByRole("heading", { name: "BLEngine" })).toBeVisible();
  // The channel is a real WebSocket and the daemon answered `hello`.
  await expect(page.getByTestId("phase")).toHaveText("connected");
  await expect(page.getByTestId("host-backend")).toHaveText("fake");
  await expect(page.getByTestId("host-platform")).toHaveText("test");
  await expect(page.getByTestId("adapter-name")).toHaveText("Fake Adapter");

  await page.getByRole("button", { name: "Scan 5s" }).click();
  const advertisement = page.getByTestId("advertisement");
  await expect(advertisement).toHaveCount(1);
  await expect(advertisement).toContainText("FakePeripheral");
});

test("a scan filter reaches the radio instead of post-filtering", async ({ page }) => {
  await page.goto(daemon.url);
  await expect(page.getByTestId("phase")).toHaveText("connected");

  // Baseline: the unfiltered scan reports the fake peer.
  await page.getByRole("button", { name: "Scan 5s" }).click();
  await expect(page.getByTestId("advertisement")).toHaveCount(1);

  // A service the peer does not advertise: the daemon's scan predicate excludes it, so
  // the run finishes with nothing to show. If the field were ignored, the row above would
  // reappear and this assertion would fail.
  await page.getByTestId("scan-service").fill("1815");
  await page.getByRole("button", { name: "Scan 5s" }).click();
  await expect(page.getByTestId("scan-note")).toHaveText("scan finished", { timeout: 15000 });
  await expect(page.getByTestId("advertisement")).toHaveCount(0);

  // The same form with a matching service reports the peer again.
  await page.getByTestId("scan-service").fill("fff0");
  await page.getByRole("button", { name: "Scan 5s" }).click();
  await expect(page.getByTestId("advertisement")).toHaveCount(1);
  await expect(page.getByTestId("advertisement")).toContainText("FakePeripheral");
});

test("cancel stops a connect the peer never answers", async ({ page }) => {
  await page.goto(daemon.url);
  await expect(page.getByTestId("phase")).toHaveText("connected");

  // The fake advertises this peer only when the scan asks for its service, and its connect
  // is never answered — a peer that walked away mid-connect.
  await page.getByTestId("scan-service").fill("fd980000-0000-4000-8000-000000000000");
  await page.getByRole("button", { name: "Scan 5s" }).click();
  await expect(page.getByTestId("advertisement")).toHaveCount(1);
  await expect(page.getByTestId("advertisement")).toContainText("FakeBlockedPeer");

  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByTestId("pending-operation")).toContainText("connecting");

  await page.getByRole("button", { name: "Cancel" }).click();
  // The platform accepted the cancellation, and the operation's own terminal follows.
  await expect(page.getByText(/cancel connect: requested/)).toBeVisible();
  await expect(page.getByText(/bleng\.cancelled/)).toBeVisible();
  await expect(page.getByTestId("pending-operation")).toHaveCount(0);
  await expect(page.getByTestId("phase")).toHaveText("connected");
});

test("a second link to the same peer is refused, not merged into the first", async ({
  page,
}) => {
  await page.goto(daemon.url);
  await expect(page.getByTestId("phase")).toHaveText("connected");

  await page.getByRole("button", { name: "Scan 5s" }).click();
  await expect(page.getByTestId("advertisement")).toHaveCount(1);

  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByTestId("connection")).toContainText("connection");

  // Bleng allows one link per peripheral, so a second connect to the same peer is the
  // engine's typed refusal. The dashboard must keep the first view and say why, instead of
  // inventing a second connection or dropping the one it has.
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText(/bleng\.busy\.peripheral/)).toBeVisible();
  await expect(page.getByTestId("connection")).toContainText("connection");
  await expect(page.getByTestId("connection-tab")).toHaveCount(0);
  await expect(page.getByTestId("phase")).toHaveText("connected");
});

test("connect and discover GATT reach the daemon", async ({ page }) => {
  await page.goto(daemon.url);
  await expect(page.getByTestId("phase")).toHaveText("connected");

  await page.getByRole("button", { name: "Scan 5s" }).click();
  await expect(page.getByTestId("advertisement")).toHaveCount(1);

  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByTestId("connection")).toContainText("connection");

  await page.getByRole("button", { name: "Discover GATT" }).click();
  // The GATT answer is a frame, not an `invoke` result: the log line proves the round trip.
  await expect(page.getByText(/gatt: 1 service\(s\)/)).toBeVisible();
});

test("the strict CSP keeps the dashboard's stylesheet and fonts", async ({ page }) => {
  // The daemon serves `default-src 'none'; script-src 'self'; style-src 'self';
  // font-src 'self'` with no `unsafe-inline`. A dropped stylesheet or font would not
  // fail any functional assertion, so this test asks the rendered document directly
  // and turns every policy violation into a failure.
  const violations: string[] = [];
  page.on("console", (message) => {
    if (/content security policy/i.test(message.text())) {
      violations.push(message.text());
    }
  });
  page.on("pageerror", (error) => violations.push(String(error)));

  await page.goto(daemon.url);
  await expect(page.getByTestId("phase")).toHaveText("connected");

  // A StyleX token reaching the rendered root means the linked atomic stylesheet
  // was applied (the theme declares these on <html>).
  const token = await page.evaluate(() =>
    getComputedStyle(document.documentElement).getPropertyValue("--color-text-primary").trim(),
  );
  expect(token).not.toBe("");

  // The neutral theme's font is a same-origin woff2, allowed by `font-src 'self'`.
  const fontFamily = await page.evaluate(
    () => getComputedStyle(document.body).fontFamily,
  );
  expect(fontFamily).toContain("Figtree");
  const fontLoaded = await page.evaluate(async () => {
    await document.fonts.ready;
    return document.fonts.check("12px Figtree");
  });
  expect(fontLoaded).toBe(true);

  expect(violations).toEqual([]);
});

test("without the fragment token the page refuses instead of connecting", async ({ page }) => {
  await page.goto(daemon.url.replace(/#.*$/, ""));

  await expect(page.getByText(/No token in the URL/)).toBeVisible();
  await expect(page.getByTestId("phase")).toHaveText(/cannot connect/);
});
