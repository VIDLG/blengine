import { createBlengCentral } from '@blengine/react-native-bleng'
import type {
  BlengAdapterObservation, BlengAdapterSnapshot, BlengConnection, BlengPeripheral, BlengScan,
} from '@blengine/react-native-bleng'
import { formatPlainHex, resolveDeclaredGattTarget } from '@blengine/scene-contract'
import type { ProbeTarget } from './probeTarget'
import type { HarnessPlan } from './sceneRunner'

export function validSystemProbePlan(plan: HarnessPlan): boolean {
  const [open, hold, recover, close] = plan.steps
  return plan.scene === 'ios-system-loss' && typeof plan.run_id === 'string' && !!plan.run_id.trim() &&
    plan.sequenced_handoffs === true && plan.steps.length === 4 &&
    open?.op === 'systemProbe' && open.phase === 'open' &&
    hold?.op === 'handoff' && hold.action === 'hold-verify' &&
    recover?.op === 'systemProbe' && recover.phase === 'recover' &&
    close?.op === 'systemProbe' && close.phase === 'close' &&
    plan.steps.every(({ timeout_ms: ms }) => typeof ms === 'number' && Number.isSafeInteger(ms) && ms > 0 && ms <= 86_400_000)
}

function remaining(deadline: number): number {
  const ms = deadline - Date.now()
  if (ms <= 0) throw new Error('system probe step timed out')
  return ms
}

// initialize and close have no caller-supplied timeout. A timeout never certifies retirement.
async function lifecycle(deadline: number, start: () => Promise<unknown>): Promise<void> {
  const ms = remaining(deadline)
  let timer: ReturnType<typeof setTimeout> | undefined
  try {
    await Promise.race([
      start(),
      new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(new Error('system probe lifecycle timed out')), ms)
      }),
    ])
    remaining(deadline)
  } finally {
    clearTimeout(timer)
  }
}

type AdapterFact = Omit<BlengAdapterSnapshot, 'name'>

export class SystemProbe {
  private readonly central = createBlengCentral()
  private scan?: BlengScan
  private scanStarted = false
  private peer?: BlengPeripheral
  private platformId?: string
  private connection?: BlengConnection
  private observation?: BlengAdapterObservation
  private readonly adapter: AdapterFact[] = []
  readonly recovery: Record<string, unknown> = { adapter: this.adapter }

  constructor(private readonly target: ProbeTarget) {}

  private async findPeer(deadline: number): Promise<BlengPeripheral> {
    this.scanStarted = false
    this.scan = this.central.beginScan({ exactName: this.target.nameA })
    await this.scan.waitUntilStarted(remaining(deadline))
    this.scanStarted = true
    for (;;) {
      const event = await this.scan.nextEvent(remaining(deadline))
      if (event.kind === 'ended') throw new Error(`system scan ended: ${event.ended.reason}`)
      const { localName, peripheral } = event.advertisement
      if (localName !== this.target.nameA) continue
      const activeScan = this.scan
      this.scan = undefined
      this.scanStarted = false
      try {
        await activeScan.beginStop().wait(remaining(deadline))
      } finally {
        try { activeScan.detach() } catch {}
      }
      if (!peripheral.key.trim()) throw new Error('missing system probe peripheral key')
      return peripheral
    }
  }

  private async connectAndRead(deadline: number, former?: BlengConnection) {
    const peer = await this.findPeer(deadline)
    const link = peer.key
    if (this.peer) {
      // CoreBluetooth may invalidate all peripheral capabilities on permission loss. Only a
      // fresh adoption of the original inventory identity can attest a changed scan key.
      let expected = this.peer
      if (link !== expected.key && this.platformId) {
        expected = await this.central.beginAdoptPlatform(this.platformId).wait(remaining(deadline))
      }
      if (link !== expected.key || !expected.samePeripheral(peer)) {
        throw new Error('system probe peer changed')
      }
    }
    this.peer = peer
    this.connection = await peer.beginConnect().wait(remaining(deadline))
    if (former) {
      if (former.sameConnection(this.connection)) throw new Error('system probe reused former connection')
      this.recovery.differentConnection = true
    }
    const session = await this.connection.beginDiscoverGatt().wait(remaining(deadline))
    const target = resolveDeclaredGattTarget(
      session.services.flatMap(service => service.characteristics.map(characteristic => ({
        uuid: characteristic.uuid, characteristic, serviceUuid: service.uuid,
      }))), this.target.readUuid,
    )
    if (!target.entry) throw new Error(`system probe ${this.target.readUuid} target: ${target.status}`)
    const { characteristic, serviceUuid } = target.entry
    const hex = formatPlainHex(await characteristic.beginRead().wait(remaining(deadline)))
    if (hex !== this.target.expectedHex) throw new Error(`unexpected system probe value: ${hex}`)
    if (!former && serviceUuid) {
      const devices = await this.central.beginDeviceQuery('connected', [serviceUuid]).wait(remaining(deadline))
      this.platformId = devices.find(device => device.connected && device.key === link)?.platformId
    }
    remaining(deadline)
    return { link, hex }
  }

  private async recover(deadline: number) {
    const former = this.connection
    if (!former || !this.observation) throw new Error('system probe is not open')
    const { reason } = await former.awaitEnd(remaining(deadline))
    this.recovery.terminal = reason
    if (reason !== 'unrequested') throw new Error(`unexpected system link terminal: ${reason}`)
    this.connection = undefined

    let lost = false
    for (;;) {
      const event = await this.observation.nextEvent(remaining(deadline))
      if (event.kind === 'ended') throw new Error(`system adapter observation ended: ${event.ended.reason}`)
      const { state, scanAuthorization, connectionAuthorization } = event.snapshot
      this.adapter.push({ state, scanAuthorization, connectionAuthorization })
      if (state === 'poweredOff' || state === 'unavailable' || state === 'resetting') lost = true
      if (lost && state === 'poweredOn' && scanAuthorization === 'authorized' &&
          connectionAuthorization === 'authorized') break
    }
    this.observation.detach()
    this.observation = undefined
    const read = await this.connectAndRead(deadline, former)
    return { ...read, ...this.recovery }
  }

  async step(phase: string | undefined, timeoutMs: number): Promise<Record<string, unknown>> {
    const deadline = Date.now() + timeoutMs
    switch (phase) {
      case 'open': {
        await lifecycle(deadline, () => this.central.initialize())
        const read = await this.connectAndRead(deadline)
        // The native cursor queues changes in order even while JS is suspended. Install it
        // before publishing the request, then drain after ACK with the recovery budget.
        this.observation = this.central.beginAdapterObservation()
        return read
      }
      case 'recover':
        return this.recover(deadline)
      case 'close':
        if (!this.connection) throw new Error('missing recovered connection')
        await this.connection.beginDisconnect().wait(remaining(deadline))
        this.connection = undefined
        await lifecycle(deadline, () => this.central.close())
        return { zero: true }
      default:
        throw new Error(`unknown system probe phase: ${phase}`)
    }
  }

  async cleanup(): Promise<void> {
    try { this.observation?.detach() } catch {}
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
    try { await this.connection?.beginDisconnect().wait(5_000) } catch {}
    if (!this.central.isClosed) await lifecycle(Date.now() + 10_000, () => this.central.close())
  }
}
