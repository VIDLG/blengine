import { readdirSync, readFileSync, writeFileSync } from "node:fs";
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
 * Two families exist, selected by `BLENG_DESKTOP_SCENES` (default `fake`):
 *
 * - `fake` — plans with no `radio-`/`mobile-radio-` prefix (the same rule `just tauri::scenes`
 *   and `tauri::ios-scenes` use). They run against `--backend fake` in CI.
 * - `radio` — the `radio-` plans, which need a real controller and, for `radio-gatt`, the nRF52840
 *   fixture. The daemon backend comes from `BLENG_DESKTOP_BACKEND` (e.g. `apple`),
 *   and `handoff` steps write into `BLENG_RADIO_COORDINATION`.
 */

const here = dirname(fileURLToPath(import.meta.url));
// tests/consumers/desktop/e2e → tests/scenes
const SCENES = resolve(here, "../../../scenes");

function plans(): Plan[] {
  const scope = process.env.BLENG_DESKTOP_SCENES ?? "fake";
  if (scope === "radio" && (process.env.BLENG_DESKTOP_BACKEND ?? "fake") === "fake") {
    throw new Error("BLENG_DESKTOP_SCENES=radio needs BLENG_DESKTOP_BACKEND to name a real backend");
  }
  return readdirSync(SCENES)
    .filter((file) => file.endsWith(".json"))
    .map((file) => file.slice(0, -".json".length))
    .filter((name) => {
      const desktopRadio = name.startsWith("radio-");
      const anyRadio = desktopRadio || name.startsWith("mobile-radio-");
      if (scope === "all") return true;
      if (scope === "radio") return desktopRadio;
      return !anyRadio;
    })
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
    const destination = process.env.BLENG_DESKTOP_SCENE_RECEIPT;
    if (destination) {
      const runId = process.env.BLENG_DESKTOP_SCENE_RUN_ID;
      if (!runId) throw new Error("A managed desktop receipt requires a run ID");
      const evidence = {
        plan: { ...plan, run_id: runId },
        receipt: { ...receipt, run_id: runId },
      };
      writeFileSync(destination, JSON.stringify(evidence, null, 2) + "\n", { flag: "wx" });
    }
    await testInfo.attach(`${plan.scene}.receipt.json`, {
      body: JSON.stringify(receipt, null, 2),
      contentType: "application/json",
    });
  });
}
