import { existsSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { type Page } from "@playwright/test";

/**
 * One scene plan, as `tests/scenes/*.json` stores it.
 *
 * The plans are lane-neutral data: the Tauri workbench runs them with its in-process webview
 * executor (`tests/consumers/tauri-bleng/src/scene.rs`) and this consumer runs the same files
 * with Playwright. The step bodies below are ports of that executor's injected scripts, so the
 * two lanes agree on *semantics*, not just on syntax:
 *
 * - `wait` without `timeout_ms` is an immediate assertion;
 * - `tap` prefers an exact label, then a substring, and refuses a disabled control;
 * - `type` writes through the native value setter so React sees the change;
 * - `read` records either the joined text or the first node containing a needle.
 */
export interface Plan {
  scene: string;
  step_timeout_ms?: number;
  steps: Step[];
}

export type Step =
  | {
      op: "wait";
      id: string;
      equals?: string;
      contains?: string;
      count?: number;
      min_count?: number;
      timeout_ms?: number;
    }
  | { op: "tap"; id?: string; text?: string; within?: string; within_text?: string }
  | { op: "type"; id: string; text: string; within?: string; within_text?: string }
  | { op: "read"; id: string; contains?: string; optional?: boolean; as: string }
  | { op: "sleep"; ms: number }
  /**
   * A device-lane host action: writing the fixture's coordination marker. It has no DOM body, so
   * this lane performs it only when `BLENG_RADIO_COORDINATION` names the fixture's directory;
   * otherwise it refuses by name instead of pretending it ran.
   */
  | { op: "handoff"; action: string };

/** What one `query_script` call returns: the same shape the Rust executor reads. */
interface QueryResult {
  found: boolean;
  count: number;
  texts: string[];
  text: string;
}

const POLL_MS = 50;
const handoffs: { name: string; acked: boolean }[] = JSON.parse(
  readFileSync(new URL("../../../scenes/spec/handoffs.json", import.meta.url), "utf8"),
).actions;

/** A `data-testid` query over the rendered document. */
async function query(page: Page, testid: string): Promise<QueryResult> {
  return page.evaluate((id) => {
    const els = Array.from(document.querySelectorAll(`[data-testid="${id}"]`));
    const texts = els.map((el) => (el.textContent || "").trim());
    return { found: els.length > 0, count: els.length, texts, text: texts.join("\n") };
  }, testid);
}

function matches(
  last: QueryResult,
  equals: string | undefined,
  contains: string | undefined,
  count: number | undefined,
  minCount: number | undefined,
): boolean {
  if (count !== undefined && last.count !== count) return false;
  if (minCount !== undefined && last.count < minCount) return false;
  if (count === undefined && minCount === undefined && !last.found) return false;
  if (equals !== undefined && last.text.trim() !== equals) return false;
  if (contains !== undefined && !last.text.includes(contains)) return false;
  return true;
}

function expectation(
  id: string,
  equals: string | undefined,
  contains: string | undefined,
  count: number | undefined,
  minCount: number | undefined,
): string {
  const parts: string[] = [];
  if (equals !== undefined) parts.push(`text == ${JSON.stringify(equals)}`);
  if (contains !== undefined) parts.push(`text contains ${JSON.stringify(contains)}`);
  if (count !== undefined) parts.push(`count == ${count}`);
  if (minCount !== undefined) parts.push(`count >= ${minCount}`);
  return `\`${id}\` did not match: expected ${parts.join(" and ") || "existence"}`;
}

/** Runs one step. Throws with the executor's wording when it cannot be satisfied. */
async function runStep(page: Page, step: Step): Promise<string | null> {
  switch (step.op) {
    case "wait": {
      const budget = step.timeout_ms ?? 0;
      const deadline = Date.now() + budget;
      let last = await query(page, step.id);
      for (;;) {
        if (matches(last, step.equals, step.contains, step.count, step.min_count)) {
          return null;
        }
        if (Date.now() >= deadline) {
          throw new Error(
            `${expectation(step.id, step.equals, step.contains, step.count, step.min_count)} ` +
              `within ${budget} ms; last read ${JSON.stringify(last)}`,
          );
        }
        await page.waitForTimeout(POLL_MS);
        last = await query(page, step.id);
      }
    }
    case "tap": {
      const result = await page.evaluate(
        ({ id, text, within, withinText }) => {
          const scopes = within
            ? Array.from(document.querySelectorAll(`[data-testid="${within}"]`))
            : [document];
          const scope =
            !withinText || withinText === ""
              ? scopes[0]
              : scopes.find((node) => (node.textContent || "").includes(withinText));
          if (!scope) return { clicked: false, reason: "scope-missing" };
          const label = (el: Element) => (el.textContent || "").trim();
          const wanted = text ?? "";
          const candidates = Array.from(scope.querySelectorAll(id ? `[data-testid="${id}"]` : "button"));
          const target =
            wanted === ""
              ? candidates[0]
              : candidates.find((el) => label(el) === wanted) ||
                candidates.find((el) => label(el).includes(wanted));
          if (!target) {
            return { clicked: false, reason: "not-found", candidates: candidates.map(label) };
          }
          if ((target as HTMLButtonElement).disabled) {
            return { clicked: false, reason: "disabled", text: label(target) };
          }
          (target as HTMLElement).click();
          return { clicked: true, text: label(target) };
        },
        { id: step.id, text: step.text, within: step.within, withinText: step.within_text },
      );
      if (!result.clicked) {
        throw new Error(`\`tap\` did not click anything: ${JSON.stringify(result)}`);
      }
      return null;
    }
    case "type": {
      const result = await page.evaluate(
        ({ id, text, within, withinText }) => {
          const scopes = within
            ? Array.from(document.querySelectorAll(`[data-testid="${within}"]`))
            : [document];
          const scope =
            !withinText || withinText === ""
              ? scopes[0]
              : scopes.find((node) => (node.textContent || "").includes(withinText));
          if (!scope) return { typed: false, reason: "scope-missing" };
          const el = scope.querySelector(`[data-testid="${id}"]`);
          if (!el) return { typed: false, reason: "missing" };
          const prototype =
            el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
          const setter = Object.getOwnPropertyDescriptor(prototype, "value")!.set!;
          setter.call(el, text);
          el.dispatchEvent(new Event("input", { bubbles: true }));
          return { typed: true, value: (el as HTMLInputElement).value };
        },
        { id: step.id, text: step.text, within: step.within, withinText: step.within_text },
      );
      if (!result.typed) {
        throw new Error(`\`type\` did not reach an input: ${JSON.stringify(result)}`);
      }
      return null;
    }
    case "read": {
      const value = await query(page, step.id);
      if (step.contains !== undefined) {
        const match = value.texts.find((text) => text.includes(step.contains!));
        if (match === undefined) {
          if (step.optional) return "null";
          throw new Error(`\`read\` found no \`${step.id}\` containing ${JSON.stringify(step.contains)}`);
        }
        return match;
      }
      if (!value.found) {
        if (step.optional) return "null";
        throw new Error(`\`read\` found no \`${step.id}\`; last read ${JSON.stringify(value)}`);
      }
      return value.text;
    }
    case "sleep":
      await page.waitForTimeout(step.ms);
      return null;
    case "handoff": {
      const directory = process.env.BLENG_RADIO_COORDINATION;
      if (!directory) {
        throw new Error(
          "`handoff` is a device-lane step: it writes a fixture coordination marker, and this " +
            "lane needs BLENG_RADIO_COORDINATION to name the fixture's directory",
        );
      }
      const entry = handoffs.find(({ name }) => name === step.action);
      if (!entry) throw new Error(`unknown handoff: ${step.action}`);
      const request = join(directory, entry.name);
      const ack = `${request}-applied`;
      if (entry.acked) rmSync(ack, { force: true });
      const temporary = `${request}.req.tmp`;
      writeFileSync(temporary, "ready\n", { encoding: "ascii", flag: "wx" });
      renameSync(temporary, request);
      if (entry.acked) {
        const deadline = performance.now() + 15_000;
        while (!existsSync(ack)) {
          if (performance.now() >= deadline) throw new Error(`no acknowledgement for ${entry.name}`);
          await page.waitForTimeout(POLL_MS);
        }
        rmSync(ack);
      }
      return null;
    }
  }
}

/** Every observation a plan recorded, keyed by its `as` label. */
export interface Receipt {
  scene: string;
  verdict: "passed";
  steps_executed: number;
  observations: Record<string, string | null>;
}

/**
 * Runs one plan against an already-open page and returns its receipt.
 *
 * The page must be on the daemon's URL; the plan itself decides what to tap and when.
 */
export async function runPlan(page: Page, plan: Plan): Promise<Receipt> {
  const observations: Record<string, string | null> = {};
  for (const [index, step] of plan.steps.entries()) {
    try {
      const recorded = await runStep(page, step);
      if (step.op === "read") {
        observations[step.as] = recorded;
      }
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      throw new Error(`${plan.scene} step ${index} (${step.op}): ${detail}`);
    }
  }
  return {
    scene: plan.scene,
    verdict: "passed",
    steps_executed: plan.steps.length,
    observations,
  };
}
