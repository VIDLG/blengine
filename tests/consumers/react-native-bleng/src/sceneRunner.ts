import { NativeModules, Platform } from 'react-native'
import {
  awaitHarnessRetirement, closeErrorText, failHarnessRetirement, getHarnessNode,
  harnessResetFailure, resetHarnessSurface,
} from './sceneHarnessRegistry'
import { DualProbe, validDualProbePlan } from './dualProbe'
import { parseProbeTarget } from './probeTarget'
import type { DualProbeTarget, ProbeTarget } from './probeTarget'
import { SystemProbe, validSystemProbePlan } from './systemProbe'

export interface SceneBridge {
  readText(relativePath: string): Promise<string | null>
  writeText(relativePath: string, content: string): Promise<void>
  deletePath(relativePath: string): Promise<void>
  exists(relativePath: string): Promise<boolean>
}

export interface ConditionSpec {
  id?: string
  exists?: boolean
  enabled?: boolean
  label?: string
  labelContains?: string
  status?: Record<string, string>
}

export interface HarnessPlan {
  scene: string
  mode?: string
  run_id?: string
  step_timeout_ms?: number
  sequenced_handoffs?: boolean
  steps: HarnessStep[]
}

export interface HarnessStep extends ConditionSpec {
  op: string
  text?: string
  as?: string
  action?: string
  phase?: string
  target?: ProbeTarget | DualProbeTarget
  for?: number
  timeout?: number
  any?: ConditionSpec[]
  until?: ConditionSpec
  advance?: string
  maxTaps?: number
  step?: string
  required?: boolean
  timeout_ms?: number
  payload?: Record<string, unknown>
}

export interface StepRecord {
  index: number
  op: string
  step: HarnessStep
  ok: boolean
  elapsed_ms: number
  observed?: Record<string, unknown>
  failure?: string
}

export interface SceneReceipt {
  schema_version: 1
  driver: string
  scene: string
  run_id?: string
  verdict: 'passed' | 'failed' | 'plan-error'
  steps: StepRecord[]
  observations: Record<string, string>
  failure: string | null
  started_at_ms: number
  duration_ms: number
}

const PLAN_NAME = 'bleng-scene.json'
const CLAIM_NAME = 'bleng-scene-claim.txt'
const HANDOFF_DIR = 'handoff'
// Mobile projection of tests/scenes/spec/handoffs.json, pinned by test_handoff_vocabulary.py.
const HANDOFF_ACKED = new Map<string, boolean>([
  ['subscription-enabled', false],
  ['subscription-disabled', false],
  ['connected', false],
  ['publish', true],
  ['hold-arm', true],
  ['hold-verify', true],
  ['hold-release', true],
  ['hold-reject', true],
  ['drop', true],
  ['withdraw', true],
  ['resume', true],
  ['background', true],
  ['activate', true],
])
const STATUS_ID = 'run-status'
const DEFAULT_STEP_TIMEOUT_MS = 30_000
const POLL_MS = 50
const WATCHER_POLL_MS = 100
const PLAN_PARSE_GRACE_MS = 1_000
const MAX_SEEN_RUN_IDS = 256

function sleep(ms: number): Promise<void> {
  return new Promise(resolve => {
    setTimeout(resolve, ms)
  })
}

function monotonicMs(): number {
  return typeof performance !== 'undefined' && typeof performance.now === 'function'
    ? performance.now()
    : Date.now()
}

function defaultBridge(): SceneBridge | undefined {
  const mod = NativeModules?.BlengSceneBridge as SceneBridge | undefined
  if (
    mod
    && typeof mod.readText === 'function'
    && typeof mod.writeText === 'function'
    && typeof mod.deletePath === 'function'
    && typeof mod.exists === 'function'
  ) {
    return mod
  }
  return undefined
}

function driverName(platformOS: string = Platform.OS): string {
  return platformOS === 'ios' ? 'ios-scene-driver' : 'android-scene-driver'
}

export function receiptFileName(runId?: string): string {
  return runId ? `bleng-scene-receipt-${runId}.json` : 'bleng-scene-receipt.json'
}

export function parseStatusMap(raw: string): Record<string, string> {
  const map: Record<string, string> = {}
  for (const token of raw.split(';')) {
    const trimmed = token.trim()
    const eq = trimmed.indexOf('=')
    if (eq > 0) {
      map[trimmed.slice(0, eq)] = trimmed.slice(eq + 1)
    }
  }
  return map
}

function matchesStatus(raw: string, expected: Record<string, string>): boolean {
  const parsed = parseStatusMap(raw)
  for (const [key, value] of Object.entries(expected)) {
    if (parsed[key] !== value) return false
  }
  return true
}

function checkCondition(spec: ConditionSpec): { matched: boolean; observed: string } {
  const id = spec.id ?? ''
  const node = getHarnessNode(id)
  if (spec.exists === false) {
    return { matched: node === undefined, observed: node === undefined ? 'absent' : 'present' }
  }
  if (node === undefined) {
    return { matched: false, observed: 'absent' }
  }
  const text = node.text ? node.text() : ''
  const disabled = node.disabled ? node.disabled() : false
  if (spec.enabled !== undefined) {
    const isEnabled = !disabled
    if (isEnabled !== spec.enabled) {
      return { matched: false, observed: isEnabled ? 'enabled' : 'disabled' }
    }
  }
  if (spec.label !== undefined && text.trim() !== spec.label.trim()) {
    return { matched: false, observed: text }
  }
  if (spec.labelContains !== undefined && !text.includes(spec.labelContains)) {
    return { matched: false, observed: text }
  }
  if (spec.status !== undefined && !matchesStatus(text, spec.status)) {
    return { matched: false, observed: text }
  }
  return { matched: true, observed: text || (spec.enabled !== undefined ? (!disabled ? 'enabled' : 'disabled') : 'present') }
}

function readAdvanceCounter(key: string): number {
  const node = getHarnessNode(STATUS_ID)
  const raw = node?.text ? node.text() : ''
  const parsed = parseStatusMap(raw)
  const n = Number(parsed[key] ?? '0')
  return Number.isFinite(n) ? n : 0
}

const MAX_STEP_TIMEOUT_MS = 86_400_000
const MAX_STEP_TIMEOUT_SECS = MAX_STEP_TIMEOUT_MS / 1000
const MAX_TAP_ATTEMPTS = 10_000

function normalizeTimeoutMs(raw: number): number {
  if (!Number.isFinite(raw) || raw >= MAX_STEP_TIMEOUT_MS) {
    return MAX_STEP_TIMEOUT_MS
  }
  const ms = Math.ceil(raw)
  return ms < 1 ? 1 : ms
}

function normalizeDurationSecsToMs(secs: number): number {
  if (!Number.isFinite(secs) || secs >= MAX_STEP_TIMEOUT_SECS) {
    return MAX_STEP_TIMEOUT_MS
  }
  return normalizeTimeoutMs(secs * 1000)
}

function normalizeDurationSecs(raw: unknown, fallbackSecs: number): number {
  if (typeof raw !== 'number' || !Number.isFinite(raw) || raw <= 0) {
    return fallbackSecs
  }
  return raw >= MAX_STEP_TIMEOUT_SECS ? MAX_STEP_TIMEOUT_SECS : raw
}

function normalizeMaxTaps(raw: unknown, fallback: number): number {
  if (typeof raw !== 'number' || !Number.isFinite(raw) || raw <= 0) {
    return fallback
  }
  if (raw >= MAX_TAP_ATTEMPTS) {
    return MAX_TAP_ATTEMPTS
  }
  const taps = Math.ceil(raw)
  return taps < 1 ? 1 : taps
}

function stepTimeoutMs(step: HarnessStep, defaultMs: number): number {
  if (typeof step.timeout_ms === 'number' && Number.isFinite(step.timeout_ms) && step.timeout_ms > 0) {
    return normalizeTimeoutMs(step.timeout_ms)
  }
  if (typeof step.timeout === 'number' && Number.isFinite(step.timeout) && step.timeout > 0) {
    return normalizeDurationSecsToMs(step.timeout)
  }
  return defaultMs
}

function padSeq(seq: number): string {
  return String(seq).padStart(3, '0')
}

async function performHandoff(
  bridge: SceneBridge,
  seq: number,
  action: string,
  payload: Record<string, unknown>,
  timeoutMs: number,
  sequenced: boolean,
): Promise<void> {
  const acked = HANDOFF_ACKED.get(action)
  if (acked === undefined) throw new Error(`unsupported mobile handoff: ${action}`)
  const reqName = sequenced ? `${HANDOFF_DIR}/${padSeq(seq)}-${action}.req` : `${HANDOFF_DIR}/${action}`
  await bridge.writeText(reqName, `${JSON.stringify(payload)}\n`)
  // A reader may first see a gate after the receipt. The next plan clears stale files.
  if (!acked) return

  const ackName = sequenced ? `${HANDOFF_DIR}/${padSeq(seq)}-${action}.ack` : `${HANDOFF_DIR}/${action}-applied`
  const deadline = monotonicMs() + timeoutMs
  try {
    while (monotonicMs() < deadline) {
      if (await bridge.exists(ackName)) return
      await sleep(POLL_MS)
    }
    throw new Error(`handoff ${action} timed out after ${timeoutMs}ms waiting for ${ackName}`)
  } finally {
    await bridge.deletePath(reqName).catch(() => {})
    await bridge.deletePath(ackName).catch(() => {})
  }
}

async function pressAndCheckRetirement(press: () => void, deadline: number): Promise<void> {
  press()
  if (!await awaitHarnessRetirement(deadline - monotonicMs())) {
    throw new Error(harnessResetFailure())
  }
}

export async function executeHarnessPlan(
  plan: HarnessPlan,
  bridge: SceneBridge,
  options?: { platformOS?: string; resetBeforeRun?: boolean },
): Promise<SceneReceipt> {
  const platformOS = options?.platformOS ?? Platform.OS
  const startedAt = Date.now()
  const runStartMono = monotonicMs()
  const records: StepRecord[] = []
  const observations: Record<string, string> = {}
  let failure: string | null = null
  const rawDefaultTimeout = plan.step_timeout_ms
  const defaultTimeout =
    typeof rawDefaultTimeout === 'number' &&
    Number.isFinite(rawDefaultTimeout) &&
    rawDefaultTimeout > 0
      ? normalizeTimeoutMs(rawDefaultTimeout)
      : DEFAULT_STEP_TIMEOUT_MS
  const sequenced = plan.sequenced_handoffs === true
  let handoffSeq = 0
  let inBackground = false

  await bridge.deletePath(HANDOFF_DIR)
  const ready = options?.resetBeforeRun === false
    ? await awaitHarnessRetirement()
    : await resetHarnessSurface()
  if (!ready) failure = `harness surface reset failed before scene start: ${harnessResetFailure()}`

  let probe: DualProbe | SystemProbe | undefined
  const system = plan.scene === 'ios-system-loss' || plan.steps.some(step => step.op === 'systemProbe')
  if (system && !validSystemProbePlan(plan)) failure ??= 'invalid system probe plan'
  if (system && platformOS !== 'ios' && platformOS !== 'test') failure ??= 'system probe requires iOS'
  const dual = plan.scene === 'dual-att-progress' || plan.scene === 'dual-link-survival' ||
    plan.steps.some(step => step.op === 'dualProbe')
  if (dual && !validDualProbePlan(plan)) failure ??= 'invalid dual probe plan'

  let index = 0
  while (failure === null && index < plan.steps.length) {
    const step = plan.steps[index]
    const stepStart = monotonicMs()
    const timeoutMs = stepTimeoutMs(step, defaultTimeout)
    try {
      switch (step.op) {
        case 'systemProbe':
        case 'dualProbe': {
          if (!probe) {
            const target = parseProbeTarget(plan)
            probe = 'nameB' in target ? new DualProbe(target) : new SystemProbe(target)
          }
          const observed = await probe.step(step.phase, timeoutMs)
          records.push({
            index,
            op: step.op,
            step,
            ok: true,
            elapsed_ms: Math.round(monotonicMs() - stepStart),
            observed: { phase: step.phase, ...observed },
          })
          index += 1
          break
        }

        case 'answerAlert': {
          if (step.required === true) {
            throw new Error('required system alert cannot be answered from in-process JS runner')
          }
          records.push({
            index,
            op: step.op,
            step,
            ok: true,
            elapsed_ms: Math.round(monotonicMs() - stepStart),
            observed: { answered: false, reason: 'inproc-js' },
          })
          index += 1
          break
        }

        case 'activate': {
          // Only dispatch a host activate handoff when the runner actually moved the app to the
          // background; foreground plans are already active, matching Tauri `scene.rs`.
          if (inBackground) {
            handoffSeq += 1
            const payload: Record<string, unknown> = {}
            if (plan.run_id) payload.run_id = plan.run_id
            await performHandoff(bridge, handoffSeq, 'activate', payload, timeoutMs, sequenced)
            inBackground = false
          }
          records.push({
            index,
            op: step.op,
            step,
            ok: true,
            elapsed_ms: Math.round(monotonicMs() - stepStart),
            observed: { active: true },
          })
          index += 1
          break
        }

        case 'handoff': {
          const action = step.action ?? ''
          if (!action) throw new Error('handoff step missing action')
          handoffSeq += 1
          const payload: Record<string, unknown> =
            step.payload && typeof step.payload === 'object' && !Array.isArray(step.payload)
              ? { ...step.payload }
              : {}
          if (plan.run_id) payload.run_id = plan.run_id
          await performHandoff(bridge, handoffSeq, action, payload, timeoutMs, sequenced)
          records.push({
            index,
            op: step.op,
            step,
            ok: true,
            elapsed_ms: Math.round(monotonicMs() - stepStart),
            observed: { handoff: action },
          })
          index += 1
          break
        }

        case 'background': {
          const seconds = normalizeDurationSecs(step.for, 3)
          // Coalesce immediately following managed host handoffs (currently `publish`) + optional
          // `activate` into one compound host request on both iOS and Android. Any non-managed
          // handoff or payload-carrying handoff stops lookahead so nothing is silently dropped.
          const MANAGED_AFTER_DWELL = new Set(['publish'])
          const afterDwell: string[] = []
          const coalescedIndices: number[] = []
          let maxCoalescedTimeoutMs = 0
          {
            let lookahead = index + 1
            while (lookahead < plan.steps.length) {
              const next = plan.steps[lookahead]
              if (
                next.op === 'handoff' &&
                next.action &&
                MANAGED_AFTER_DWELL.has(next.action) &&
                next.payload === undefined
              ) {
                afterDwell.push(next.action)
                coalescedIndices.push(lookahead)
                maxCoalescedTimeoutMs = Math.max(maxCoalescedTimeoutMs, stepTimeoutMs(next, 0))
                lookahead += 1
                continue
              }
              if (next.op === 'activate') {
                afterDwell.push('activate')
                coalescedIndices.push(lookahead)
                lookahead += 1
                break
              }
              break
            }
          }
          handoffSeq += 1
          const payload: Record<string, unknown> = { seconds }
          if (plan.run_id) payload.run_id = plan.run_id
          if (afterDwell.length > 0) payload.after_dwell = afterDwell
          const bgTimeout = Math.max(
            timeoutMs,
            maxCoalescedTimeoutMs,
            normalizeDurationSecsToMs(seconds + 45),
          )
          await performHandoff(bridge, handoffSeq, 'background', payload, bgTimeout, sequenced)
          inBackground = !afterDwell.includes('activate')
          const elapsed = Math.round(monotonicMs() - stepStart)
          records.push({
            index,
            op: step.op,
            step,
            ok: true,
            elapsed_ms: elapsed,
            observed: {
              background: `not-foreground for=${(elapsed / 1000).toFixed(2)}s`,
            },
          })
          for (const extraIdx of coalescedIndices) {
            const extra = plan.steps[extraIdx]
            records.push({
              index: extraIdx,
              op: extra.op,
              step: extra,
              ok: true,
              elapsed_ms: 0,
              observed:
                extra.op === 'handoff'
                  ? { handoff: extra.action ?? 'coalesced' }
                  : { active: true },
            })
          }
          index += 1 + coalescedIndices.length
          break
        }

        case 'tap': {
          const id = step.id ?? ''
          const deadline = monotonicMs() + timeoutMs
          let tapped = false
          let lastReason = `node ${id} absent`
          while (monotonicMs() < deadline) {
            const node = getHarnessNode(id)
            if (node?.press) {
              const isDisabled = node.disabled ? node.disabled() : false
              if (!isDisabled) {
                await pressAndCheckRetirement(node.press, deadline)
                tapped = true
                break
              }
              lastReason = `node ${id} disabled`
            }
            await sleep(POLL_MS)
          }
          if (!tapped) {
            throw new Error(`tap ${id} failed after ${timeoutMs}ms: ${lastReason}`)
          }
          records.push({
            index,
            op: step.op,
            step,
            ok: true,
            elapsed_ms: Math.round(monotonicMs() - stepStart),
            observed: { tapped: id },
          })
          await sleep(1)
          index += 1
          break
        }

        case 'setText': {
          const id = step.id ?? ''
          const value = step.text ?? ''
          const deadline = monotonicMs() + timeoutMs
          let applied = false
          let hasTextReader = false
          while (monotonicMs() < deadline) {
            const node = getHarnessNode(id)
            if (node?.setText) {
              hasTextReader = typeof node.text === 'function'
              node.setText(value)
              applied = true
              break
            }
            await sleep(POLL_MS)
          }
          if (!applied) {
            throw new Error(`setText ${id} failed: input absent after ${timeoutMs}ms`)
          }
          // Wait for React to commit the updated text into the synchronous layout registry
          // so an immediately following `tap` never invokes a stale render closure.
          if (hasTextReader) {
            let committed = false
            const commitDeadline = Math.min(deadline, monotonicMs() + 2_000)
            while (monotonicMs() < commitDeadline) {
              const current = getHarnessNode(id)
              if (current?.text && current.text() === value) {
                committed = true
                break
              }
              await sleep(5)
            }
            if (!committed) {
              throw new Error(`setText ${id} failed: updated value did not commit within 2000ms`)
            }
          } else {
            await sleep(1)
          }
          records.push({
            index,
            op: step.op,
            step,
            ok: true,
            elapsed_ms: Math.round(monotonicMs() - stepStart),
            observed: { typed: id, value },
          })
          index += 1
          break
        }

        case 'read': {
          const id = step.id ?? ''
          const alias = step.as ?? id
          const deadline = monotonicMs() + timeoutMs
          let text: string | undefined
          while (monotonicMs() < deadline) {
            const node = getHarnessNode(id)
            if (node?.text) {
              text = node.text()
              break
            }
            await sleep(POLL_MS)
          }
          if (text === undefined) {
            throw new Error(`read ${id} failed: node absent after ${timeoutMs}ms`)
          }
          observations[alias] = text
          records.push({
            index,
            op: step.op,
            step,
            ok: true,
            elapsed_ms: Math.round(monotonicMs() - stepStart),
            observed: { text, ...(id ? { [id]: text } : {}) },
          })
          index += 1
          break
        }

        case 'wait': {
          const deadline = monotonicMs() + timeoutMs
          let matched = false
          let lastObserved = ''
          while (monotonicMs() < deadline) {
            const check = checkCondition(step)
            lastObserved = check.observed
            if (check.matched) {
              matched = true
              break
            }
            await sleep(POLL_MS)
          }
          if (!matched) {
            throw new Error(
              `wait ${step.id ?? ''} timed out after ${timeoutMs}ms (last=${lastObserved})`,
            )
          }
          records.push({
            index,
            op: step.op,
            step,
            ok: true,
            elapsed_ms: Math.round(monotonicMs() - stepStart),
            observed: { text: lastObserved, ...(step.id ? { [step.id]: lastObserved } : {}) },
          })
          index += 1
          break
        }

        case 'waitAny': {
          const candidates = step.any ?? []
          if (candidates.length === 0) throw new Error('waitAny requires non-empty any list')
          const deadline = monotonicMs() + timeoutMs
          let matchedBranch = -1
          let lastObserved = ''
          while (monotonicMs() < deadline) {
            for (let branch = 0; branch < candidates.length; branch += 1) {
              const check = checkCondition(candidates[branch])
              lastObserved = check.observed
              if (check.matched) {
                matchedBranch = branch
                break
              }
            }
            if (matchedBranch >= 0) break
            await sleep(POLL_MS)
          }
          if (matchedBranch < 0) {
            throw new Error(`waitAny timed out after ${timeoutMs}ms (last=${lastObserved})`)
          }
          records.push({
            index,
            op: step.op,
            step,
            ok: true,
            elapsed_ms: Math.round(monotonicMs() - stepStart),
            observed: { waitAny: String(matchedBranch), text: lastObserved },
          })
          index += 1
          break
        }

        case 'tapUntil': {
          const id = step.id ?? ''
          const until = step.until
          if (!until) throw new Error('tapUntil requires an until condition')
          const maxTaps = normalizeMaxTaps(step.maxTaps, 40)
          const advanceKey = step.advance
          const deadline = monotonicMs() + timeoutMs
          let matched = false
          let lastObserved = ''
          let taps = 0
          const initialAdvance = advanceKey ? readAdvanceCounter(advanceKey) : 0

          while (monotonicMs() < deadline) {
            if (!advanceKey || readAdvanceCounter(advanceKey) > initialAdvance) {
              const check = checkCondition(until)
              lastObserved = check.observed
              if (check.matched) {
                matched = true
                break
              }
            }
            if (taps >= maxTaps) {
              // Give the final tap a brief grace window to settle (matching Tauri `scene.rs`).
              const finalGrace = Math.min(deadline, monotonicMs() + 1_500)
              while (monotonicMs() < finalGrace) {
                if (!advanceKey || readAdvanceCounter(advanceKey) > initialAdvance) {
                  const check = checkCondition(until)
                  lastObserved = check.observed
                  if (check.matched) {
                    matched = true
                    break
                  }
                }
                await sleep(POLL_MS)
              }
              break
            }
            const button = getHarnessNode(id)
            if (button?.press && !(button.disabled ? button.disabled() : false)) {
              const beforeTap = advanceKey ? readAdvanceCounter(advanceKey) : 0
              await pressAndCheckRetirement(button.press, deadline)
              taps += 1
              // Wait briefly for the triggered action to settle or advance its counter.
              const settleDeadline = Math.min(deadline, monotonicMs() + (advanceKey ? 15_000 : 120))
              while (monotonicMs() < settleDeadline) {
                await sleep(POLL_MS)
                if (advanceKey) {
                  if (readAdvanceCounter(advanceKey) > beforeTap) break
                } else if (checkCondition(until).matched) {
                  break
                }
              }
            } else {
              await sleep(POLL_MS)
            }
          }
          if (!matched) {
            throw new Error(
              `tapUntil ${id} failed after ${taps} taps / ${timeoutMs}ms (last=${lastObserved})`,
            )
          }
          records.push({
            index,
            op: step.op,
            step,
            ok: true,
            elapsed_ms: Math.round(monotonicMs() - stepStart),
            observed: {
              ...(until.id ? { [until.id]: `exists label=${lastObserved}` } : {}),
              taps,
              text: lastObserved,
            },
          })
          index += 1
          break
        }

        case 'still': {
          const seconds = normalizeDurationSecs(step.for, 1)
          const waitDeadline = monotonicMs() + timeoutMs
          let lastObserved = ''
          // First wait until the condition holds, then require it to stay true continuously for `for` seconds.
          let entered = false
          while (monotonicMs() < waitDeadline) {
            const check = checkCondition(step)
            lastObserved = check.observed
            if (check.matched) {
              entered = true
              break
            }
            await sleep(POLL_MS)
          }
          if (!entered) {
            throw new Error(
              `still ${step.id ?? ''} never matched within ${timeoutMs}ms (last=${lastObserved})`,
            )
          }
          const holdStart = monotonicMs()
          const holdDeadline = holdStart + normalizeDurationSecsToMs(seconds)
          while (monotonicMs() < holdDeadline) {
            const check = checkCondition(step)
            lastObserved = check.observed
            if (!check.matched) {
              throw new Error(
                `still ${step.id ?? ''} broke condition before ${seconds}s (observed=${lastObserved})`,
              )
            }
            await sleep(POLL_MS)
          }
          {
            const finalCheck = checkCondition(step)
            lastObserved = finalCheck.observed
            if (!finalCheck.matched) {
              throw new Error(
                `still ${step.id ?? ''} broke condition at hold end (observed=${lastObserved})`,
              )
            }
          }
          const heldSecs = ((monotonicMs() - holdStart) / 1000).toFixed(2)
          records.push({
            index,
            op: step.op,
            step,
            ok: true,
            elapsed_ms: Math.round(monotonicMs() - stepStart),
            observed: { still: `${heldSecs}s`, text: lastObserved },
          })
          index += 1
          break
        }

        default:
          throw new Error(`unsupported scene step op: ${step.op}`)
      }
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err)
      failure = `step ${index} (${step.op}): ${message}`
      records.push({
        index,
        op: step.op,
        step,
        ok: false,
        elapsed_ms: Math.round(monotonicMs() - stepStart),
        failure: message,
        ...(step.op === 'dualProbe' || step.op === 'systemProbe' ? {
          observed: {
            phase: step.phase,
            ...(probe instanceof SystemProbe && step.phase === 'recover' ? probe.recovery : {}),
          },
        } : {}),
      })
      if (probe) {
        // Probes own their own Central, outside the Workbench unmount path. In particular,
        // cleanup can be a no-op after logical close even though the zero receipt failed.
        if (step.phase === 'close') {
          failHarnessRetirement(`probe retirement failed: ${closeErrorText(err)}`)
        }
        try {
          await probe.cleanup()
        } catch (cleanupError) {
          const detail = closeErrorText(cleanupError)
          failHarnessRetirement(`probe cleanup failed: ${detail}`)
          failure += `; cleanup: ${detail}`
        }
      }
      break
    }
  }

  const durationMs = Math.round(monotonicMs() - runStartMono)
  return {
    schema_version: 1,
    driver: driverName(platformOS),
    scene: typeof plan.scene === 'string' ? plan.scene : 'unknown',
    ...(plan.run_id ? { run_id: plan.run_id } : {}),
    verdict: failure === null ? 'passed' : 'failed',
    steps: records,
    observations,
    failure,
    started_at_ms: startedAt,
    duration_ms: durationMs,
  }
}

export function startSceneWatcher(bridgeOverride?: SceneBridge): () => void {
  const bridge = bridgeOverride ?? defaultBridge()
  if (!bridge) return () => {}

  let stopped = false
  let running = false
  const seenRunIds = new Set<string>()
  let parseFailureSince: number | null = null

  const rememberRunId = (runId: string): void => {
    seenRunIds.add(runId)
    if (seenRunIds.size > MAX_SEEN_RUN_IDS) {
      const oldest = seenRunIds.values().next().value
      if (oldest !== undefined) seenRunIds.delete(oldest)
    }
  }

  const removeCurrentPlan = async (runId: string): Promise<boolean> => {
    // The next plan can arrive as soon as the host sees the receipt.
    const raw = await bridge.readText(PLAN_NAME)
    if (!raw) return false
    try {
      if (JSON.parse(raw)?.run_id !== runId) return false
    } catch {
      return false // The next copy may still be in progress.
    }
    await bridge.deletePath(PLAN_NAME)
    return true
  }

  const planError = async (failure: string, plan?: Partial<HarnessPlan>): Promise<void> => {
    const scene = typeof plan?.scene === 'string' ? plan.scene : 'unknown'
    const receipt: SceneReceipt = {
      schema_version: 1,
      driver: driverName(),
      scene,
      ...(typeof plan?.run_id === 'string' && plan.run_id.length > 0 ? { run_id: plan.run_id } : {}),
      verdict: 'plan-error',
      steps: [],
      observations: {},
      failure,
      started_at_ms: Date.now(),
      duration_ms: 0,
    }
    await bridge.writeText(receiptFileName(typeof plan?.run_id === 'string' ? plan.run_id : undefined), `${JSON.stringify(receipt, null, 2)}\n`)
  }

  const tick = async (): Promise<void> => {
    if (stopped || running) return
    running = true
    try {
      const raw = await bridge.readText(PLAN_NAME)
      if (raw !== null && raw.trim() !== '') {
        let plan: HarnessPlan
        try {
          plan = JSON.parse(raw) as HarnessPlan
          parseFailureSince = null
        } catch (err) {
          // On iOS, `devicectl device copy to` writes non-atomically. Give an in-flight copy
          // a brief grace window across watcher ticks before declaring a plan error and
          // deleting the file.
          const now = monotonicMs()
          if (parseFailureSince === null) {
            parseFailureSince = now
            return
          }
          if (now - parseFailureSince < PLAN_PARSE_GRACE_MS) {
            return
          }
          parseFailureSince = null
          await bridge.deletePath(PLAN_NAME).catch(() => {})
          const message = err instanceof Error ? err.message : String(err)
          await planError(`invalid plan JSON: ${message}`)
          return
        }
        if (!plan || typeof plan !== 'object' || Array.isArray(plan)) {
          await bridge.deletePath(PLAN_NAME).catch(() => {})
          await planError('invalid plan: root must be a JSON object')
          return
        }
        const rawRunId = plan.run_id
        if (
          rawRunId !== undefined &&
          rawRunId !== null &&
          (typeof rawRunId !== 'string' ||
            rawRunId.length === 0 ||
            rawRunId.startsWith('.') ||
            rawRunId.endsWith('.') ||
            rawRunId.includes('..') ||
            !/^[A-Za-z0-9._-]+$/.test(rawRunId))
        ) {
          await bridge.deletePath(PLAN_NAME).catch(() => {})
          await planError(
            'invalid plan: run_id must be a safe non-empty filename token',
            typeof plan.scene === 'string' ? { scene: plan.scene } : undefined,
          )
          return
        }
        const runId = typeof rawRunId === 'string' ? rawRunId : undefined
        // Check read-only duplicate suppression before planError so retried copies or colliding
        // malformed plans never clobber an already sealed receipt or loop endlessly.
        if (runId && (seenRunIds.has(runId) || await bridge.exists(receiptFileName(runId)))) {
          await removeCurrentPlan(runId)
          return
        }
        if (plan.scene !== undefined && plan.scene !== null && typeof plan.scene !== 'string') {
          if (runId) {
            await planError('invalid plan: scene must be a string', { run_id: runId })
            rememberRunId(runId)
            await removeCurrentPlan(runId)
          } else {
            await bridge.deletePath(PLAN_NAME).catch(() => {})
            await planError('invalid plan: scene must be a string')
          }
          return
        }
        const stepsMalformed =
          !Array.isArray(plan.steps) ||
          plan.steps.some(step => !step || typeof step !== 'object' || Array.isArray(step))
        if (stepsMalformed) {
          if (runId) {
            await planError('invalid plan: steps must be an array of step objects', plan)
            rememberRunId(runId)
            await removeCurrentPlan(runId)
          } else {
            await bridge.deletePath(PLAN_NAME).catch(() => {})
            await planError('invalid plan: steps must be an array of step objects', plan)
          }
          return
        }
        const consumeFirst = plan.scene === 'ios-system-loss'
        if (runId) {
          let duplicate: boolean
          try {
            duplicate = seenRunIds.has(runId) || await bridge.exists(receiptFileName(runId)) ||
              (await bridge.readText(CLAIM_NAME))?.trim() === runId.trim()
            if (!duplicate) await bridge.writeText(CLAIM_NAME, runId)
          } catch (err) {
            await planError(`cannot claim scene: ${String(err)}`, plan)
            await removeCurrentPlan(runId)
            return
          }
          if (duplicate) {
            await removeCurrentPlan(runId)
            return
          }
          rememberRunId(runId)
          if (consumeFirst && !await removeCurrentPlan(runId)) return
        } else {
          // Legacy unscoped plans have no run_id for deduplication; unlink before running.
          await bridge.deletePath(PLAN_NAME).catch(() => {})
        }
        try {
          const receipt = await executeHarnessPlan(plan, bridge)
          await bridge.writeText(
            receiptFileName(plan.run_id),
            `${JSON.stringify(receipt, null, 2)}\n`,
          )
        } catch (err) {
          const message = err instanceof Error ? err.message : String(err)
          await planError(`scene execution failed: ${message}`, plan)
        }
        // For ordinary run-scoped plans, avoid unlinking during a devicectl copy.
        if (runId && !consumeFirst) await removeCurrentPlan(runId)
      } else {
        parseFailureSince = null
      }
    } catch (err) {
      console.warn('BlengSceneRunner watcher error:', err)
    } finally {
      running = false
    }
  }

  const timer = setInterval(() => {
    void tick()
  }, WATCHER_POLL_MS)

  return () => {
    stopped = true
    clearInterval(timer)
  }
}
