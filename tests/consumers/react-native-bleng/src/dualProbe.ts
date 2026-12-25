import { createBlengCentral } from '@blengine/react-native-bleng'
import type {
  BlengConnection, BlengGattCharacteristic, BlengOperation, BlengPeripheral, BlengScan,
} from '@blengine/react-native-bleng'
import { formatPlainHex, resolveDeclaredGattTarget } from '@blengine/scene-contract'
import type { DualProbeTarget } from './probeTarget'
import type { HarnessPlan } from './sceneRunner'

// Reject incomplete or reordered plans before opening the owner or arming a fixture.
export function validDualProbePlan(plan: HarnessPlan): boolean {
  const overlap = plan.scene === 'dual-att-progress'
  if (!overlap && plan.scene !== 'dual-link-survival') return false
  const expected = [
    'open',
    ...(overlap ? ['hold-arm', 'beginB', 'hold-verify'] : []),
    'readA',
    ...(overlap ? ['hold-release', 'finishB'] : []),
    'leaveA', 'survivorB', 'close',
  ]
  return typeof plan.run_id === 'string' && plan.run_id.trim() !== '' &&
    plan.sequenced_handoffs === true && plan.steps.length === expected.length &&
    expected.every((name, index) => {
      const step = plan.steps[index]
      return name.startsWith('hold-')
        ? step.op === 'handoff' && step.action === name
        : step.op === 'dualProbe' && step.phase === name
    })
}

type Link = { key: string; connection: BlengConnection }

function remaining(deadline: number): number {
  const ms = deadline - Date.now()
  if (ms <= 0) throw new Error('dual probe step timed out')
  return ms
}

async function lifecycle(deadline: number, start: () => Promise<unknown>): Promise<void> {
  const ms = remaining(deadline)
  let timer: ReturnType<typeof setTimeout> | undefined
  try {
    await Promise.race([
      start(),
      new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(new Error('dual probe lifecycle timed out')), ms)
      }),
    ])
    remaining(deadline)
  } finally {
    clearTimeout(timer)
  }
}

/** One scene owns one Central, including partial opens and the outstanding B reservation. */
export class DualProbe {
  private readonly central = createBlengCentral()
  private scan?: BlengScan
  private scanStarted = false
  private a?: Link
  private b?: Link
  private targetB?: BlengGattCharacteristic
  private held?: BlengOperation<Uint8Array>

  constructor(private readonly target: DualProbeTarget) {}

  private async discover(link: Link, deadline: number): Promise<BlengGattCharacteristic> {
    const session = await link.connection.beginDiscoverGatt().wait(remaining(deadline))
    const { entry, status } = resolveDeclaredGattTarget(
      session.services.flatMap(service => service.characteristics), this.target.readUuid,
    )
    if (!entry) throw new Error(`dual probe ${this.target.readUuid} target: ${status}`)
    return entry
  }

  private async read(link: Link, operation: BlengOperation<Uint8Array>, deadline: number) {
    const hex = formatPlainHex(await operation.wait(remaining(deadline)))
    if (hex !== this.target.expectedHex) throw new Error(`unexpected dual probe value: ${hex}`)
    return { link: link.key, hex }
  }

  private async open(deadline: number) {
    await lifecycle(deadline, () => this.central.initialize())
    this.scanStarted = false
    this.scan = this.central.beginScan()
    await this.scan.waitUntilStarted(remaining(deadline))
    this.scanStarted = true
    let a: BlengPeripheral | undefined
    let b: BlengPeripheral | undefined
    while (!a || !b) {
      const event = await this.scan.nextEvent(remaining(deadline))
      if (event.kind === 'ended') throw new Error(`dual scan ended: ${event.ended.reason}`)
      const { localName, peripheral } = event.advertisement
      if (localName === this.target.nameA) a = peripheral
      if (localName === this.target.nameB) b = peripheral
    }
    const activeScan = this.scan
    this.scan = undefined
    this.scanStarted = false
    try {
      await activeScan.beginStop().wait(remaining(deadline))
    } finally {
      try { activeScan.detach() } catch {}
    }

    // The public string identity is the native peer key. Each peer connects exactly once.
    const keyA = a.key
    const keyB = b.key
    if (!keyA.trim() || !keyB.trim() || keyA.trim() === keyB.trim() || a.samePeripheral(b)) {
      throw new Error('dual probe requires two distinct native peripheral keys')
    }
    this.a = { key: keyA, connection: await a.beginConnect().wait(remaining(deadline)) }
    this.b = { key: keyB, connection: await b.beginConnect().wait(remaining(deadline)) }
    if (this.a.connection.sameConnection(this.b.connection)) {
      throw new Error('dual probe received the same connection twice')
    }
    this.targetB = await this.discover(this.b, deadline)
    return { a: keyA, b: keyB }
  }

  async step(phase: string | undefined, timeoutMs: number): Promise<Record<string, unknown>> {
    const deadline = Date.now() + timeoutMs
    if (phase === 'open') return this.open(deadline)
    if (!this.b || !this.targetB) throw new Error('dual probe is not open')
    switch (phase) {
      case 'beginB':
        // Submission is immediate. Consume this exact operation only after hold-release.
        this.held = this.targetB.beginRead()
        return {}
      case 'readA': {
        if (!this.a) throw new Error('missing connection A')
        const target = await this.discover(this.a, deadline)
        return this.read(this.a, target.beginRead(), deadline)
      }
      case 'finishB': {
        if (!this.held) throw new Error('missing held read B')
        const result = await this.read(this.b, this.held, deadline)
        this.held = undefined
        return result
      }
      case 'leaveA': {
        if (!this.a) throw new Error('missing connection A')
        const link = this.a.key
        await this.a.connection.beginDisconnect().wait(remaining(deadline))
        this.a = undefined
        return { link }
      }
      case 'survivorB':
        return this.read(this.b, this.targetB.beginRead(), deadline)
      case 'close':
        await this.b.connection.beginDisconnect().wait(remaining(deadline))
        this.b = undefined
        // close() rejects on residual native resources even when isClosed is true.
        await lifecycle(deadline, () => this.central.close())
        return { zero: true }
      default:
        throw new Error(`unknown dual probe phase: ${phase}`)
    }
  }

  async cleanup(): Promise<void> {
    // Any submission can throw synchronously. Keep trying the remaining cleanup on failure.
    try { await this.held?.cancel() } catch {}
    const scan = this.scan
    const started = this.scanStarted
    this.scan = undefined
    this.scanStarted = false
    if (scan) {
      if (started) {
        try { await scan.beginStop().wait(5_000) } catch {}
      } else {
        try { await scan.cancelStart() } catch {}
      }
      try { scan.detach() } catch {}
    }
    for (const link of [this.a, this.b]) {
      try { await link?.connection.beginDisconnect().wait(5_000) } catch {}
    }
    if (!this.central.isClosed) {
      await lifecycle(Date.now() + 10_000, () => this.central.close())
    }
  }
}
