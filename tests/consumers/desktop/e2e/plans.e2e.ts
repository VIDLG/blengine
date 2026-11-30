import { readdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { test } from "@playwright/test";

import { startDaemon, type Daemon } from "./daemon";
import { runPlan, type Plan } from "./plan";

/**
 * Every shared scene plan, run against the real daemon in a real browser.
 *
 * The plans are the lane-neutral data in `tests/scenes/`: the Tauri workbench runs the same files
 * in its in-process webview, and the mobile lanes run them in-process on the phone. This consumer
 * is the third driver, so a plan change is judged by three independent executors.
 *
 * A fake-backend plan has no `radio-`/`mobile-radio-` prefix (the same rule `just tauri::scenes`
 * and `tauri::ios-scenes` use); the real-radio plans need hardware and belong to those lanes.
 */

const here = dirname(fileURLToPath(import.meta.url));
// tests/consumers/desktop/e2e → tests/scenes
const SCENES = resolve(here, "../../../scenes");

function plans(): Plan[] {
  return readdirSync(SCENES)
    .filter((file) => file.endsWith(".json"))
    .map((file) => file.slice(0, -".json".length))
    .filter((name) => !name.startsWith("radio-") && !name.startsWith("mobile-radio-"))
    .sort()
    .map((name) => JSON.parse(readFileSync(join(SCENES, `${name}.json`), "utf8")) as Plan);
}

let daemon: Daemon;

test.beforeEach(async () => {
  daemon = await startDaemon();
});

test.afterEach(async () => {
  await daemon.stop();
});

for (const plan of plans()) {
  test(`scene ${plan.scene}`, async ({ page }, testInfo) => {
    await page.goto(daemon.url);
    // `hello` is what makes the surface addressable; every plan assumes it, and the plan's own
    // first step asserts the phase it cares about.
    await page.getByTestId("phase").waitFor();

    const receipt = await runPlan(page, plan);
    await testInfo.attach(`${plan.scene}.receipt.json`, {
      body: JSON.stringify(receipt, null, 2),
      contentType: "application/json",
    });
  });
}
