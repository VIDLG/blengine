import { NativeModules, Platform } from 'react-native'
import { getHarnessNode, resetHarnessSurface } from './sceneHarnessRegistry'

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
const HANDOFF_DIR = 'handoff'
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

function stepTimeoutMs(step: HarnessStep, defaultMs: number): number {
  if (typeof step.timeout_ms === 'number' && Number.isFinite(step.timeout_ms) && step.timeout_ms > 0) {
    return step.timeout_ms
  }
  if (typeof step.timeout === 'number' && Number.isFinite(step.timeout) && step.timeout > 0) {
    return step.timeout * 1000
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
  const reqName = sequenced ? `${HANDOFF_DIR}/${padSeq(seq)}-${action}.req` : `${HANDOFF_DIR}/${action}`
  const ackName = sequenced ? `${HANDOFF_DIR}/${padSeq(seq)}-${action}.ack` : `${HANDOFF_DIR}/${action}-applied`
  await bridge.writeText(reqName, `${JSON.stringify(payload)}\n`)
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    if (await bridge.exists(ackName)) {
      await bridge.deletePath(reqName).catch(() => {})
      await bridge.deletePath(ackName).catch(() => {})
      return
    }
    await sleep(POLL_MS)
  }
  throw new Error(`handoff ${action} timed out after ${timeoutMs}ms waiting for ${ackName}`)
}

export async function executeHarnessPlan(
  plan: HarnessPlan,
  bridge: SceneBridge,
  options?: { platformOS?: string; resetBeforeRun?: boolean },
): Promise<SceneReceipt> {
  const platformOS = options?.platformOS ?? Platform.OS
  const startedAt = Date.now()
  const records: StepRecord[] = []
  const observations: Record<string, string> = {}
  let failure: string | null = null
  const defaultTimeout = plan.step_timeout_ms ?? DEFAULT_STEP_TIMEOUT_MS
  const sequenced = plan.sequenced_handoffs === true
  let handoffSeq = 0
  let inBackground = false

  await bridge.deletePath(HANDOFF_DIR)
  if (options?.resetBeforeRun !== false) {
    await resetHarnessSurface()
  }

  let index = 0
  while (index < plan.steps.length) {
    const step = plan.steps[index]
    const stepStart = Date.now()
    const timeoutMs = stepTimeoutMs(step, defaultTimeout)
    try {
      switch (step.op) {
        case 'answerAlert': {
          if (step.required === true) {
            throw new Error('required system alert cannot be answered from in-process JS runner')
          }
          records.push({
            index,
            op: step.op,
            step,
            ok: true,
            elapsed_ms: Date.now() - stepStart,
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
            elapsed_ms: Date.now() - stepStart,
            observed: { active: true },
          })
          index += 1
          break
        }

        case 'handoff': {
          const action = step.action ?? ''
          if (!action) throw new Error('handoff step missing action')
          handoffSeq += 1
          const payload: Record<string, unknown> = {}
          if (plan.run_id) payload.run_id = plan.run_id
          await performHandoff(bridge, handoffSeq, action, payload, timeoutMs, sequenced)
          records.push({
            index,
            op: step.op,
            step,
            ok: true,
            elapsed_ms: Date.now() - stepStart,
            observed: { handoff: action },
          })
          index += 1
          break
        }

        case 'background': {
          const seconds = typeof step.for === 'number' && step.for > 0 ? step.for : 3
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
                if (typeof next.timeout_ms === 'number') {
                  maxCoalescedTimeoutMs = Math.max(maxCoalescedTimeoutMs, next.timeout_ms)
                } else if (typeof next.timeout === 'number') {
                  maxCoalescedTimeoutMs = Math.max(maxCoalescedTimeoutMs, Math.round(next.timeout * 1000))
                }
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
          const bgTimeout = Math.max(timeoutMs, maxCoalescedTimeoutMs, (seconds + 45) * 1000)
          await performHandoff(bridge, handoffSeq, 'background', payload, bgTimeout, sequenced)
          inBackground = !afterDwell.includes('activate')
          const elapsed = Date.now() - stepStart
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
          const deadline = Date.now() + timeoutMs
          let tapped = false
          let lastReason = `node ${id} absent`
          while (Date.now() < deadline) {
            const node = getHarnessNode(id)
            if (node?.press) {
              const isDisabled = node.disabled ? node.disabled() : false
              if (!isDisabled) {
                node.press()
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
            elapsed_ms: Date.now() - stepStart,
            observed: { tapped: id },
          })
          await sleep(1)
          index += 1
          break
        }

        case 'setText': {
          const id = step.id ?? ''
          const value = step.text ?? ''
          const deadline = Date.now() + timeoutMs
          let applied = false
          while (Date.now() < deadline) {
            const node = getHarnessNode(id)
            if (node?.setText) {
              node.setText(value)
              applied = true
              break
            }
            await sleep(POLL_MS)
          }
          if (!applied) {
            throw new Error(`setText ${id} failed: input absent after ${timeoutMs}ms`)
          }
          records.push({
            index,
            op: step.op,
            step,
            ok: true,
            elapsed_ms: Date.now() - stepStart,
            observed: { typed: id, value },
          })
          await sleep(1)
          index += 1
          break
        }

        case 'read': {
          const id = step.id ?? ''
          const alias = step.as ?? id
          const deadline = Date.now() + timeoutMs
          let text: string | undefined
          while (Date.now() < deadline) {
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
            elapsed_ms: Date.now() - stepStart,
            observed: { text, ...(id ? { [id]: text } : {}) },
          })
          index += 1
          break
        }

        case 'wait': {
          const deadline = Date.now() + timeoutMs
          let matched = false
          let lastObserved = ''
          while (Date.now() < deadline) {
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
            elapsed_ms: Date.now() - stepStart,
            observed: { text: lastObserved, ...(step.id ? { [step.id]: lastObserved } : {}) },
          })
          index += 1
          break
        }

        case 'waitAny': {
          const candidates = step.any ?? []
          if (candidates.length === 0) throw new Error('waitAny requires non-empty any list')
          const deadline = Date.now() + timeoutMs
          let matchedBranch = -1
          let lastObserved = ''
          while (Date.now() < deadline) {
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
            elapsed_ms: Date.now() - stepStart,
            observed: { waitAny: String(matchedBranch), text: lastObserved },
          })
          index += 1
          break
        }

        case 'tapUntil': {
          const id = step.id ?? ''
          const until = step.until
          if (!until) throw new Error('tapUntil requires an until condition')
          const maxTaps = typeof step.maxTaps === 'number' && step.maxTaps > 0 ? step.maxTaps : 40
          const advanceKey = step.advance
          const deadline = Date.now() + timeoutMs
          let matched = false
          let lastObserved = ''
          let taps = 0
          const initialAdvance = advanceKey ? readAdvanceCounter(advanceKey) : 0

          while (Date.now() < deadline) {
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
              const finalGrace = Math.min(deadline, Date.now() + 1_500)
              while (Date.now() < finalGrace) {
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
              button.press()
              taps += 1
              // Wait briefly for the triggered action to settle or advance its counter.
              const settleDeadline = Math.min(deadline, Date.now() + (advanceKey ? 15_000 : 120))
              while (Date.now() < settleDeadline) {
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
            elapsed_ms: Date.now() - stepStart,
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
          const seconds = typeof step.for === 'number' && step.for > 0 ? step.for : 1
          const waitDeadline = Date.now() + timeoutMs
          let lastObserved = ''
          // First wait until the condition holds, then require it to stay true continuously for `for` seconds.
          let entered = false
          while (Date.now() < waitDeadline) {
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
          const holdStart = Date.now()
          const holdDeadline = holdStart + seconds * 1000
          while (Date.now() < holdDeadline) {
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
          const heldSecs = ((Date.now() - holdStart) / 1000).toFixed(2)
          records.push({
            index,
            op: step.op,
            step,
            ok: true,
            elapsed_ms: Date.now() - stepStart,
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
        elapsed_ms: Date.now() - stepStart,
        failure: message,
      })
      break
    }
  }

  await bridge.deletePath(HANDOFF_DIR)
  const durationMs = Date.now() - startedAt
  return {
    schema_version: 1,
    driver: driverName(platformOS),
    scene: plan.scene,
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
          const now = Date.now()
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
          const receipt: SceneReceipt = {
            schema_version: 1,
            driver: driverName(),
            scene: 'unknown',
            verdict: 'plan-error',
            steps: [],
            observations: {},
            failure: `invalid plan JSON: ${message}`,
            started_at_ms: Date.now(),
            duration_ms: 0,
          }
          await bridge.writeText(receiptFileName(), `${JSON.stringify(receipt, null, 2)}\n`)
          return
        }
        if (plan.run_id && seenRunIds.has(plan.run_id)) {
          // A retried `devicectl copy to` left a duplicate of an already-executed plan; discard
          // it without re-running the previous scene.
          await bridge.deletePath(PLAN_NAME).catch(() => {})
          return
        }
        if (plan.run_id) {
          rememberRunId(plan.run_id)
        } else {
          // Legacy unscoped plans have no run_id for deduplication; unlink before running.
          await bridge.deletePath(PLAN_NAME).catch(() => {})
        }
        const receipt = await executeHarnessPlan(plan, bridge)
        await bridge.writeText(
          receiptFileName(plan.run_id),
          `${JSON.stringify(receipt, null, 2)}\n`,
        )
        // Delete run-scoped plan only AFTER the scene finishes and the receipt is written, so
        // an in-progress `devicectl device copy to` never sees the file vanish mid-transfer.
        if (plan.run_id) {
          await bridge.deletePath(PLAN_NAME).catch(() => {})
        }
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
