import React from 'react'
import { act, render, screen, userEvent } from '@testing-library/react-native'
import { BlengOperationError, createBlengCentral } from '@blengine/react-native-bleng'
import type { BlengAdapterSnapshot, BlengCentral } from '@blengine/react-native-bleng'
import App from './App'
import { mockGattSession } from './mockGattSession'
import {
  clearHarnessRegistry, notifyHarnessEpochMounted, resetHarnessSurface, setHarnessResetHandler,
  trackPendingCentralClose,
} from './sceneHarnessRegistry'
import { executeHarnessPlan, receiptFileName, startSceneWatcher } from './sceneRunner'
import type { HarnessPlan, SceneBridge } from './sceneRunner'

jest.mock('@blengine/react-native-bleng', () => ({
  ...jest.requireActual('@blengine/react-native-bleng'),
  createBlengCentral: jest.fn(),
}))

const createCentral = jest.mocked(createBlengCentral)

class MemorySceneBridge implements SceneBridge {
  files = new Map<string, string>()

  async readText(relativePath: string): Promise<string | null> {
    return this.files.get(relativePath) ?? null
  }

  async writeText(relativePath: string, content: string): Promise<void> {
    this.files.set(relativePath, content)
  }

  async deletePath(relativePath: string): Promise<void> {
    this.files.delete(relativePath)
    const prefix = `${relativePath}/`
    for (const key of Array.from(this.files.keys())) {
      if (key.startsWith(prefix)) this.files.delete(key)
    }
  }

  async exists(relativePath: string): Promise<boolean> {
    return this.files.has(relativePath)
  }
}

const snapshot: BlengAdapterSnapshot = {
  state: 'poweredOn',
  scanAuthorization: 'authorized',
  connectionAuthorization: 'authorized',
  name: 'MockAdapter',
}

beforeEach(() => {
  jest.clearAllMocks()
  clearHarnessRegistry()
  jest.spyOn(console, 'info').mockImplementation(() => {})
  jest.spyOn(console, 'error').mockImplementation(() => {})
  createCentral.mockReturnValue({
    isClosed: false,
    initialize: jest.fn().mockResolvedValue(snapshot),
    close: jest.fn().mockResolvedValue(undefined),
  } as unknown as BlengCentral)
})

afterEach(() => {
  jest.restoreAllMocks()
})

it('drives the real mounted App through start-session, setText, navigation, read, and close-session', async () => {
  render(<App />)
  const bridge = new MemorySceneBridge()
  const plan: HarnessPlan = {
    scene: 'session-smoke',
    run_id: 'run-1',
    sequenced_handoffs: true,
    steps: [
      { op: 'wait', id: 'formal-host-title', exists: true, timeout: 1 },
      { op: 'read', id: 'run-status', as: 'initial' },
      { op: 'tap', id: 'start-session' },
      { op: 'wait', id: 'run-status', status: { state: 'started' }, timeout: 1 },
      { op: 'read', id: 'run-status', as: 'started' },
      { op: 'setText', id: 'scan-service-filter', text: '0000180d-0000-1000-8000-00805f9b34fb' },
      { op: 'wait', id: 'run-status', status: { scanFilter: '0000180d-0000-1000-8000-00805f9b34fb' }, timeout: 1 },
      { op: 'tap', id: 'workbench-probe' },
      { op: 'wait', id: 'workbench-page', label: 'Probe', timeout: 1 },
      { op: 'tap', id: 'close-session' },
      { op: 'wait', id: 'run-status', status: { state: 'closed' }, timeout: 1 },
      { op: 'read', id: 'action-ledger', as: 'ledger' },
      { op: 'read', id: 'run-status', as: 'closed' },
    ],
  }

  const receipt = await executeHarnessPlan(plan, bridge, { platformOS: 'android' })
  expect(receipt.failure).toBeNull()
  expect(receipt.verdict).toBe('passed')
  expect(receipt.driver).toBe('android-scene-driver')
  expect(receipt.run_id).toBe('run-1')
  expect(receipt.steps).toHaveLength(plan.steps.length)
  expect(receipt.observations.started).toContain('state=started')
  expect(receipt.observations.closed).toContain('state=closed')
  expect(receipt.observations.ledger).toContain('start|succeeded')
  expect(receipt.observations.ledger).toContain('close|succeeded')
  expect(receiptFileName('run-1')).toBe('bleng-scene-receipt-run-1.json')
})

describe('scene owner retirement', () => {
  const successor: HarnessPlan = {
    scene: 'session-smoke',
    steps: [{ op: 'tap', id: 'start-session' }],
  }
  const bridge = new MemorySceneBridge()

  async function startOwner(close: () => Promise<void>, terminal = false) {
    let closed = false
    createCentral.mockReturnValueOnce({
      get isClosed() { return closed },
      initialize: jest.fn().mockResolvedValue(snapshot),
      close() {
        closed = terminal
        return close()
      },
    } as unknown as BlengCentral)
    render(<App />)
    await userEvent.press(screen.getByTestId('start-session'))
    expect(screen.getByTestId('session-state')).toHaveTextContent('started')
  }

  afterEach(() => { jest.useRealTimers() })

  it('admits a successor only after the previous close succeeds', async () => {
    let finish!: () => void
    const close = jest.fn(() => new Promise<void>(resolve => { finish = resolve }))
    await startOwner(close)
    let receipt!: ReturnType<typeof executeHarnessPlan>
    await act(async () => { receipt = executeHarnessPlan(successor, bridge) })
    expect(close).toHaveBeenCalledTimes(1)
    expect(screen.getByTestId('start-session')).toBeDisabled()
    await userEvent.press(screen.getByTestId('start-session'))
    expect(createCentral).toHaveBeenCalledTimes(1)
    await act(async () => { finish() })
    expect((await receipt).verdict).toBe('passed')
    expect(close).toHaveBeenCalledTimes(1)
    expect(createCentral).toHaveBeenCalledTimes(2)
  })

  it.each([false, true])('latches a rejected reset close even after remount (isClosed=%s)', async closed => {
    const code = closed ? 'native_resources_not_zero' : 'central_busy'
    const close = jest.fn().mockRejectedValue(new BlengOperationError({
      domain: 'lifecycle', code, message: 'unverified retirement',
    }))
    await startOwner(close, closed)
    const receipt = await executeHarnessPlan(successor, bridge)
    expect(receipt).toMatchObject({ verdict: 'failed', steps: [] })
    expect(receipt.failure).toContain(`${code}: unverified retirement`)
    expect(await resetHarnessSurface()).toBe(false)
    const next = await executeHarnessPlan(successor, bridge, { resetBeforeRun: false })
    expect(next).toMatchObject({ verdict: 'failed', steps: [], failure: receipt.failure })
    expect(close).toHaveBeenCalledTimes(1)
    expect(createCentral).toHaveBeenCalledTimes(1)
  })

  it('joins a manual close already in flight instead of submitting another close', async () => {
    let reject!: (cause: Error) => void
    const close = jest.fn(() => new Promise<void>((_, fail) => { reject = fail }))
    await startOwner(close)
    await userEvent.press(screen.getByTestId('close-session'))
    let reset!: Promise<boolean>
    await act(async () => { reset = resetHarnessSurface() })
    expect(close).toHaveBeenCalledTimes(1)
    await act(async () => { reject(new Error('late rejection')) })
    expect(await reset).toBe(false)
    expect((await executeHarnessPlan(successor, bridge)).failure).toContain('late rejection')
    expect(createCentral).toHaveBeenCalledTimes(1)
  })

  it('does not mistake a manually retired owner with cleanup errors for an empty surface', async () => {
    const close = jest.fn().mockRejectedValue(new Error('leaked resources'))
    await startOwner(close, true)
    await userEvent.press(screen.getByTestId('close-session'))
    expect(screen.getByTestId('session-state')).toHaveTextContent('closedWithError')
    const receipt = await executeHarnessPlan(successor, bridge)
    expect(receipt).toMatchObject({ verdict: 'failed', steps: [] })
    expect(receipt.failure).toContain('leaked resources')
    expect(close).toHaveBeenCalledTimes(1)
    expect(createCentral).toHaveBeenCalledTimes(1)
  })

  it('checks a settled manual close even when the next plan skips remounting', async () => {
    await startOwner(jest.fn().mockRejectedValue(new Error('manual cleanup failed')), true)
    await userEvent.press(screen.getByTestId('close-session'))
    const receipt = await executeHarnessPlan(successor, bridge, { resetBeforeRun: false })
    expect(receipt).toMatchObject({ verdict: 'failed', steps: [], failure: expect.stringContaining('manual cleanup failed') })
    expect(createCentral).toHaveBeenCalledTimes(1)
  })

  it('does not use a manual replacement owner to certify the previous failed retirement', async () => {
    await startOwner(jest.fn().mockRejectedValue(new Error('first owner leaked')), true)
    await userEvent.press(screen.getByTestId('close-session'))
    await userEvent.press(screen.getByTestId('start-session'))
    expect(screen.getByTestId('session-state')).toHaveTextContent('started')
    await userEvent.press(screen.getByTestId('close-session'))
    expect(screen.getByTestId('session-state')).toHaveTextContent(/^closed$/)
    const receipt = await executeHarnessPlan(successor, bridge)
    expect(receipt).toMatchObject({ verdict: 'failed', steps: [], failure: expect.stringContaining('first owner leaked') })
    expect(createCentral).toHaveBeenCalledTimes(2)
  })

  it('does not pass a scene ending in a rejected close tap or let the next scene start', async () => {
    await startOwner(jest.fn().mockRejectedValue(new Error('cleanup refused')), true)
    await act(async () => {
      const receipt = await executeHarnessPlan({
        scene: 'session-smoke', steps: [{ op: 'tap', id: 'close-session' }],
      }, bridge, { resetBeforeRun: false })
      expect(receipt.verdict).toBe('failed')
      expect(receipt.failure).toContain('cleanup refused')
    })
    expect(screen.getByTestId('session-state')).toHaveTextContent('closedWithError')
    expect(screen.getByTestId('action-ledger')).toHaveTextContent(/close\|failed\|cleanup refused/)
    expect((await executeHarnessPlan(successor, bridge)).verdict).toBe('failed')
    expect(createCentral).toHaveBeenCalledTimes(1)
  })

  it('fails the close tap itself on timeout and does not admit an owner after a late receipt', async () => {
    jest.useFakeTimers()
    let finish!: () => void
    await startOwner(() => new Promise<void>(resolve => { finish = resolve }))
    const closing = executeHarnessPlan({
      scene: 'session-smoke', steps: [{ op: 'tap', id: 'close-session', timeout_ms: 50 }],
    }, bridge, { resetBeforeRun: false })
    await act(async () => { await jest.advanceTimersByTimeAsync(50) })
    expect(await closing).toMatchObject({
      verdict: 'failed', steps: [{ ok: false, failure: 'central close timed out' }],
    })
    await act(async () => { finish() })
    expect(await resetHarnessSurface()).toBe(false)
    expect(screen.getByTestId('start-session')).toBeDisabled()
    expect(createCentral).toHaveBeenCalledTimes(1)
  })

  it('reports a synchronous close fault as a failed scene rather than a broken React commit', async () => {
    await startOwner(() => { throw new Error('bridge fault') })
    const receipt = await executeHarnessPlan(successor, bridge)
    expect(receipt).toMatchObject({ verdict: 'failed', steps: [] })
    expect(receipt.failure).toContain('bridge fault')
    expect(createCentral).toHaveBeenCalledTimes(1)
  })

  it('keeps an explicit manual retry distinct from an automatic reset', async () => {
    const close = jest.fn().mockRejectedValueOnce(new Error('busy')).mockResolvedValueOnce(undefined)
    await startOwner(close)
    await userEvent.press(screen.getByTestId('close-session'))
    await userEvent.press(screen.getByTestId('close-session'))
    expect(screen.getByTestId('action-ledger')).toHaveTextContent(/close\|failed\|busy/)
    expect(screen.getByTestId('action-ledger')).toHaveTextContent(/close\|succeeded/)
    expect(await resetHarnessSurface()).toBe(true)
    expect(close).toHaveBeenCalledTimes(2)
  })

  it('retains a close rejection which settled before the reset started', async () => {
    trackPendingCentralClose(Promise.reject(new Error('already failed')))
    await act(async () => {})
    expect(await resetHarnessSurface()).toBe(false)
    expect((await executeHarnessPlan({ scene: 'scan', steps: [] }, bridge)).failure).toContain('already failed')
  })

  it('does not let a no-reset scene bypass a requested but not yet committed remount', async () => {
    notifyHarnessEpochMounted(0)
    const remount = jest.fn()
    setHarnessResetHandler(remount)
    try {
      const reset = resetHarnessSurface()
      const next = executeHarnessPlan({ scene: 'scan', steps: [] }, bridge, { resetBeforeRun: false })
      await act(async () => {})
      trackPendingCentralClose(Promise.reject(new Error('late unmount failure')))
      notifyHarnessEpochMounted(1)
      expect(await reset).toBe(false)
      expect(await next).toMatchObject({
        verdict: 'failed', steps: [], failure: expect.stringContaining('late unmount failure'),
      })
      expect(remount).toHaveBeenCalledTimes(1)
    } finally {
      setHarnessResetHandler(undefined)
    }
  })

  it('waits for all closes and shares one timeout budget with the remount', async () => {
    jest.useFakeTimers()
    notifyHarnessEpochMounted(0)
    setHarnessResetHandler(() => {})
    try {
      const reset = resetHarnessSurface(20)
      await jest.advanceTimersByTimeAsync(15)
      trackPendingCentralClose(Promise.resolve())
      trackPendingCentralClose(new Promise<void>(() => {}))
      notifyHarnessEpochMounted(1)
      await jest.advanceTimersByTimeAsync(5)
      expect(await reset).toBe(false)
      expect((await executeHarnessPlan(successor, bridge)).failure).toContain('central close timed out')
      expect(createCentral).not.toHaveBeenCalled()
    } finally {
      setHarnessResetHandler(undefined)
    }
  })

  it('keeps the timeout latched when native retirement eventually succeeds', async () => {
    jest.useFakeTimers()
    let finish!: () => void
    await startOwner(() => new Promise<void>(resolve => { finish = resolve }))
    let reset!: Promise<boolean>
    await act(async () => { reset = resetHarnessSurface(20) })
    await jest.advanceTimersByTimeAsync(20)
    expect(await reset).toBe(false)
    await act(async () => { finish() })
    expect(await resetHarnessSurface()).toBe(false)
    const receipt = await executeHarnessPlan(successor, bridge)
    expect(receipt).toMatchObject({ verdict: 'failed', steps: [] })
    expect(receipt.failure).toContain('timed out')
    expect(createCentral).toHaveBeenCalledTimes(1)
  })
})

const systemTarget = {
  nameA: 'RF-Test-A', readUuid: '00002a19-0000-1000-8000-00805f9b34fb', expectedHex: '524541445f31',
}
const dualTarget = { ...systemTarget, nameB: 'RF-Test-B' }
const readValue = new TextEncoder().encode('READ_1')
const customTarget = {
  nameA: 'North', readUuid: 'AABBCCDD-0011-2233-4455-66778899AABB', expectedHex: '00AF',
}

describe('managed dual probe', () => {
  const phase = (name: string) => ({ op: 'dualProbe', phase: name })
  const handoff = (action: string) => ({ op: 'handoff', action, timeout_ms: 20_000 })
  const plan = (overlap: boolean, target = dualTarget): HarnessPlan => ({
    scene: overlap ? 'dual-att-progress' : 'dual-link-survival',
    run_id: 'run-dual',
    sequenced_handoffs: true,
    steps: [
      { ...phase('open'), target },
      ...(overlap ? [handoff('hold-arm'), phase('beginB'), handoff('hold-verify')] : []),
      phase('readA'),
      ...(overlap ? [handoff('hold-release'), phase('finishB')] : []),
      phase('leaveA'), phase('survivorB'), phase('close'),
    ],
  })

  function fixture(target = dualTarget, value = readValue) {
    const calls: string[] = []
    const bridge = new MemorySceneBridge()
    const write = bridge.writeText.bind(bridge)
    bridge.writeText = async (path, payload) => {
      calls.push(path)
      expect(JSON.parse(payload)).toEqual({ run_id: 'run-dual' })
      await write(path, payload)
      await write(path.replace('.req', '.ack'), 'ready\n')
    }
    const operation = <T,>(value: T) => ({ wait: jest.fn().mockResolvedValue(value), cancel: jest.fn() })
    function peer(name: string, key: string, localName: string) {
      const beginRead = jest.fn(() => {
        calls.push(`begin ${name}`)
        const wait = jest.fn(async () => {
          calls.push(`wait ${name}`)
          return value
        })
        return { wait, cancel: jest.fn() }
      })
      const connection = {
        sameConnection: jest.fn().mockReturnValue(false),
        beginDiscoverGatt: jest.fn(() => {
          calls.push(`discover ${name}`)
          const readable = { uuid: target.readUuid.toLowerCase(), beginRead }
          return operation(mockGattSession([{ characteristics: [{ uuid: 'fff10000' }, readable] }]))
        }),
        beginDisconnect: jest.fn(() => {
          calls.push(`disconnect ${name}`)
          return operation(undefined)
        }),
      }
      const peripheral = {
        key, samePeripheral: jest.fn().mockReturnValue(false),
        beginConnect: jest.fn(() => {
          calls.push(`connect ${name}`)
          return operation(connection)
        }),
      }
      const advertisement = { localName, peripheral }
      return { advertisement, peripheral, connection, beginRead }
    }
    const a = peer('A', '71', target.nameA)
    const b = peer('B', '46', target.nameB)
    const scan = {
      waitUntilStarted: jest.fn(),
      nextEvent: jest.fn()
        .mockResolvedValueOnce({ kind: 'advertisement', advertisement: { localName: `${target.nameA}-other`, peripheral: b.peripheral } })
        .mockResolvedValueOnce({ kind: 'advertisement', advertisement: b.advertisement })
        .mockResolvedValueOnce({ kind: 'advertisement', advertisement: a.advertisement }),
      beginStop: jest.fn(() => operation(undefined)),
    }
    const central = {
      initialize: jest.fn().mockResolvedValue(snapshot),
      beginScan: jest.fn(() => scan),
      isClosed: false,
      close: jest.fn(async () => { calls.push('close') }),
    }
    createCentral.mockReturnValue(central as unknown as BlengCentral)
    return { a, b, scan, central, calls, bridge }
  }

  it.each([true, false])('records native keys and fresh reads in order (overlap=%s)', async overlap => {
    const { calls, bridge, scan, central } = fixture()
    const input = plan(overlap)
    const receipt = await executeHarnessPlan(input, bridge, { resetBeforeRun: false })
    expect(receipt.failure).toBeNull()
    expect(receipt.verdict).toBe('passed')
    expect(createCentral).toHaveBeenCalledTimes(1)
    expect(central.beginScan).toHaveBeenCalledTimes(1)
    expect(scan.beginStop).toHaveBeenCalledTimes(1)
    expect(calls).toEqual([
      'connect A', 'connect B', 'discover B',
      ...(overlap ? ['handoff/001-hold-arm.req', 'begin B', 'handoff/002-hold-verify.req'] : []),
      'discover A', 'begin A', 'wait A',
      ...(overlap ? ['handoff/003-hold-release.req', 'wait B'] : []),
      'disconnect A', 'begin B', 'wait B', 'disconnect B', 'close',
    ])
    const hex = dualTarget.expectedHex
    const observations = [
      { phase: 'open', a: '71', b: '46' },
      ...(overlap ? [{ handoff: 'hold-arm' }, { phase: 'beginB' }, { handoff: 'hold-verify' }] : []),
      { phase: 'readA', link: '71', hex },
      ...(overlap ? [{ handoff: 'hold-release' }, { phase: 'finishB', link: '46', hex }] : []),
      { phase: 'leaveA', link: '71' }, { phase: 'survivorB', link: '46', hex },
      { phase: 'close', zero: true },
    ]
    expect(receipt.steps).toMatchObject(input.steps.map(({ op }, index) => ({
      index, op, ok: true, observed: observations[index],
    })))
    expect(bridge.files.size).toBe(0)
  })

  it('matches unrelated exact names and reads the declared UUID on both links', async () => {
    const target = { ...customTarget, nameB: 'South' }
    const { bridge, central, scan } = fixture(target, Uint8Array.of(0, 0xaf))
    const receipt = await executeHarnessPlan(plan(true, target), bridge, { resetBeforeRun: false })
    expect(receipt.failure).toBeNull()
    expect(central.beginScan).toHaveBeenCalledWith()
    expect(scan.nextEvent).toHaveBeenCalledTimes(3)
    expect(receipt.steps.flatMap(step => step.observed?.hex ?? [])).toEqual(['00af', '00af', '00af'])
  })

  it('rejects malformed or misplaced targets before opening the owner', async () => {
    const { bridge, calls } = fixture()
    const reject = async (input: HarnessPlan) => {
      const receipt = await executeHarnessPlan(input, bridge, { resetBeforeRun: false })
      expect(receipt.verdict).toBe('failed')
      expect(receipt.failure).toContain('target')
    }
    for (const target of [
      null, 'bad', [], systemTarget, { ...dualTarget, extra: true },
      { ...dualTarget, nameA: '' }, { ...dualTarget, nameB: '  ' }, { ...dualTarget, nameB: 42 },
      { ...dualTarget, nameB: dualTarget.nameA }, { ...dualTarget, nameB: ` ${dualTarget.nameA} ` },
      { ...dualTarget, readUuid: '2a19' }, { ...dualTarget, readUuid: `z${dualTarget.readUuid.slice(1)}` },
      ...['', 'a', 'gg', 'aa bb', '0xff', 12].map(expectedHex => ({ ...dualTarget, expectedHex })),
    ]) {
      const input = plan(true)
      Object.assign(input.steps[0], { target })
      await reject(input)
    }
    const missing = plan(false)
    delete missing.steps[0].target
    await reject(missing)
    for (const index of [1, 2, 9]) {
      const input = plan(true)
      input.steps[index].target = dualTarget
      await reject(input)
    }
    expect(createCentral).not.toHaveBeenCalled()
    expect(calls).toEqual([])
  })

  it('rejects a missing release before opening a Central or requesting a hold', async () => {
    const input = plan(true)
    input.steps = input.steps.filter(step => step.action !== 'hold-release')
    const { bridge, calls } = fixture()
    const receipt = await executeHarnessPlan(input, bridge, { resetBeforeRun: false })
    expect(receipt.verdict).toBe('failed')
    expect(createCentral).not.toHaveBeenCalled()
    expect(calls).toEqual([])
  })

  it('cancels the held read and retires both links when verification fails', async () => {
    const { a, b, bridge, central } = fixture()
    bridge.exists = async path => {
      if (path.endsWith('hold-verify.ack')) throw new Error('verification failed')
      return bridge.files.has(path)
    }
    a.connection.beginDisconnect.mockImplementation(() => { throw new Error('already gone') })
    const receipt = await executeHarnessPlan(plan(true), bridge, { resetBeforeRun: false })
    expect(receipt.failure).toContain('verification failed')
    expect(b.beginRead.mock.results[0].value.cancel).toHaveBeenCalledTimes(1)
    expect(a.connection.beginDiscoverGatt).not.toHaveBeenCalled()
    expect(b.connection.beginDisconnect).toHaveBeenCalledTimes(1)
    expect(central.close).toHaveBeenCalledTimes(1)
    expect(bridge.files.size).toBe(0)
  })

  it.each(['71', ' 71 ', ' '])('rejects invalid B identity %p and closes the owner', async key => {
    const { a, b, central, bridge } = fixture()
    b.peripheral.key = key
    const receipt = await executeHarnessPlan(plan(false), bridge, { resetBeforeRun: false })
    expect(receipt.verdict).toBe('failed')
    expect(a.peripheral.beginConnect).not.toHaveBeenCalled()
    expect(central.close).toHaveBeenCalledTimes(1)
  })

  it('disconnects A and closes the owner when connecting B fails', async () => {
    const { b, calls, bridge } = fixture()
    b.peripheral.beginConnect.mockImplementation(() => { throw new Error('B refused') })
    const receipt = await executeHarnessPlan(plan(true), bridge, { resetBeforeRun: false })
    expect(receipt.failure).toContain('B refused')
    expect(calls).toEqual(['connect A', 'disconnect A', 'close'])
  })

  it('fails the survivor step on unexpected bytes and still retires B', async () => {
    const { b, bridge, calls } = fixture()
    b.beginRead.mockReturnValueOnce({ wait: jest.fn().mockResolvedValue(Uint8Array.of(0)), cancel: jest.fn() })
    const receipt = await executeHarnessPlan(plan(false), bridge, { resetBeforeRun: false })
    expect(receipt.verdict).toBe('failed')
    expect(receipt.steps.at(-1)).toMatchObject({ ok: false, observed: { phase: 'survivorB' } })
    expect(calls.slice(-2)).toEqual(['disconnect B', 'close'])
  })

  it('never certifies resource-zero when native retirement rejects after logical close', async () => {
    const { central, bridge } = fixture()
    central.close.mockImplementation(async () => {
      central.isClosed = true
      throw new Error('residual resources')
    })
    const receipt = await executeHarnessPlan(plan(false), bridge, { resetBeforeRun: false })
    expect(receipt.verdict).toBe('failed')
    expect(receipt.steps.at(-1)?.observed).toEqual({ phase: 'close' })
    expect(receipt.failure).toContain('residual resources')
    const next = await executeHarnessPlan(plan(false), bridge)
    expect(next).toMatchObject({ verdict: 'failed', steps: [], failure: expect.stringContaining('residual resources') })
    expect(createCentral).toHaveBeenCalledTimes(1)
  })

  it('preserves both the primary probe error and the cleanup refusal across scenes', async () => {
    const { central, bridge } = fixture(dualTarget, Uint8Array.of(0))
    central.close.mockRejectedValue(new Error('cleanup refused'))
    const receipt = await executeHarnessPlan(plan(false), bridge)
    expect(receipt.failure).toContain('unexpected dual probe value: 00; cleanup: cleanup refused')
    expect(receipt.steps.at(-1)?.observed?.phase).toBe('readA')
    const next = await executeHarnessPlan(plan(false), bridge, { resetBeforeRun: false })
    expect(next).toMatchObject({ verdict: 'failed', steps: [], failure: expect.stringContaining('cleanup refused') })
    expect(createCentral).toHaveBeenCalledTimes(1)
  })
})

describe('managed iOS system loss', () => {
  const plan = (target = systemTarget): HarnessPlan => ({
    scene: 'ios-system-loss', run_id: 'loss-1', sequenced_handoffs: true,
    steps: [
      { op: 'systemProbe', phase: 'open', timeout_ms: 30_000, target },
      { op: 'handoff', action: 'hold-verify', timeout_ms: 150_000 },
      { op: 'systemProbe', phase: 'recover', timeout_ms: 45_000 },
      { op: 'systemProbe', phase: 'close', timeout_ms: 10_000 },
    ],
  })
  const ios = { platformOS: 'ios', resetBeforeRun: false }
  const on = { state: 'poweredOn', scanAuthorization: 'authorized', connectionAuthorization: 'authorized' }
  const off = { ...on, state: 'poweredOff' }
  const denied = { state: 'unavailable', scanAuthorization: 'denied', connectionAuthorization: 'denied' }
  const req = 'handoff/001-hold-verify.req'
  const ack = 'handoff/001-hold-verify.ack'
  const hex = systemTarget.expectedHex

  function fixture(events = [off, on], target = systemTarget, value = readValue) {
    const bridge = new MemorySceneBridge()
    const operation = <T,>(value: T) => ({ wait: jest.fn().mockResolvedValue(value) })
    const name = target.nameA
    const serviceUuid = 'fff00000-0000-4000-8000-000000000000'
    function link() {
      const beginRead = jest.fn(() => operation(value))
      const service = {
        uuid: serviceUuid,
        get characteristics() { return [{ uuid: target.readUuid.toLowerCase(), beginRead }] },
      }
      const connection = {
        awaitEnd: jest.fn().mockResolvedValue({ reason: 'unrequested' }),
        sameConnection: jest.fn().mockReturnValue(false),
        beginDiscoverGatt: jest.fn(() => operation(mockGattSession([service]))),
        beginDisconnect: jest.fn(() => operation(undefined)),
      }
      const peripheral = {
        key: '71', samePeripheral: jest.fn().mockReturnValue(true),
        beginConnect: jest.fn(() => operation(connection)),
      }
      const scan = {
        waitUntilStarted: jest.fn(),
        nextEvent: jest.fn()
          .mockResolvedValueOnce({ kind: 'advertisement', advertisement: { localName: `${name}-other` } })
          .mockResolvedValueOnce({ kind: 'advertisement', advertisement: { localName: name, peripheral } }),
        beginStop: jest.fn(() => operation(undefined)),
      }
      return { connection, peripheral, scan, beginRead }
    }
    const first = link()
    const fresh = link()
    const queue: typeof events = []
    const observation = {
      nextEvent: jest.fn(async () => {
        if (!queue.length) throw new Error('adapter timeout')
        return { kind: 'snapshot', snapshot: queue.shift() }
      }),
      detach: jest.fn(),
    }
    const central = {
      initialize: jest.fn().mockResolvedValue(snapshot),
      beginScan: jest.fn().mockReturnValueOnce(first.scan).mockReturnValueOnce(fresh.scan),
      beginDeviceQuery: jest.fn(() => operation([{ key: '71', connected: true, platformId: 'private-id' }])),
      beginAdoptPlatform: jest.fn(() => operation(fresh.peripheral)),
      beginAdapterObservation: jest.fn(() => observation),
      close: jest.fn().mockResolvedValue(undefined),
    }
    createCentral.mockReturnValue(central as unknown as BlengCentral)
    const write = bridge.writeText.bind(bridge)
    bridge.writeText = async (path, payload) => {
      await write(path, payload)
      if (path !== req) return
      expect(JSON.parse(payload)).toEqual({ run_id: 'loss-1' })
      expect(central.beginAdapterObservation).toHaveBeenCalledTimes(1)
      expect(first.beginRead).toHaveBeenCalledTimes(1)
      expect(first.connection.beginDisconnect).not.toHaveBeenCalled()
      queue.push(...events)
      await write(ack, 'ready\n')
    }
    return { bridge, first, fresh, central, observation, serviceUuid }
  }

  afterEach(() => { jest.useRealTimers() })

  it('honors a late ACK and proves ordered adapter loss and fresh reads on one owner', async () => {
    jest.useFakeTimers()
    const { bridge, first, fresh, central, observation } = fixture([on, off, on])
    const start = Date.now()
    bridge.exists = async path => path === ack && bridge.files.has(path) && Date.now() - start >= 149_950
    const result = executeHarnessPlan(plan(), bridge, ios)
    await jest.advanceTimersByTimeAsync(149_900)
    expect(bridge.files.has(req)).toBe(true)
    expect(first.connection.awaitEnd).not.toHaveBeenCalled()
    expect(fresh.peripheral.beginConnect).not.toHaveBeenCalled()
    await jest.advanceTimersByTimeAsync(50)
    const receipt = await result
    expect(receipt.failure).toBeNull()
    expect(receipt.steps.map(step => step.observed)).toEqual([
      { phase: 'open', link: '71', hex },
      { handoff: 'hold-verify' },
      { phase: 'recover', link: '71', hex, terminal: 'unrequested', adapter: [on, off, on], differentConnection: true },
      { phase: 'close', zero: true },
    ])
    expect(createCentral).toHaveBeenCalledTimes(1)
    expect(central.initialize).toHaveBeenCalledTimes(1)
    expect(central.beginScan.mock.calls).toEqual(Array(2).fill([{ exactName: systemTarget.nameA }]))
    expect(first.connection.awaitEnd).toHaveBeenCalledWith(45_000)
    expect(first.connection.sameConnection).toHaveBeenCalledWith(fresh.connection)
    expect(first.connection.beginDisconnect).not.toHaveBeenCalled()
    expect(fresh.beginRead).toHaveBeenCalledTimes(1)
    expect(fresh.connection.beginDisconnect).toHaveBeenCalledTimes(1)
    expect(observation.detach).toHaveBeenCalledTimes(1)
    expect(central.close).toHaveBeenCalledTimes(1)
    expect(bridge.files.size).toBe(0)
  })

  it('uses the open target for both initial and recovered scans and reads', async () => {
    const { bridge, central } = fixture([off, on], customTarget, Uint8Array.of(0, 0xaf))
    const receipt = await executeHarnessPlan(plan(customTarget), bridge, ios)
    expect(receipt.failure).toBeNull()
    expect(central.beginScan.mock.calls).toEqual(Array(2).fill([{ exactName: customTarget.nameA }]))
    expect(receipt.steps[0].observed?.hex).toBe('00af')
    expect(receipt.steps[2].observed?.hex).toBe('00af')
  })

  it('requires a single-peer target exclusively on open', async () => {
    const { bridge } = fixture()
    const missing = plan()
    delete missing.steps[0].target
    const repeated = plan()
    repeated.steps[2].target = systemTarget
    for (const input of [missing, repeated, plan(dualTarget), plan({ ...systemTarget, nameA: ' ' })]) {
      const receipt = await executeHarnessPlan(input, bridge, ios)
      expect(receipt.verdict).toBe('failed')
      expect(receipt.failure).toContain('target')
    }
    expect(createCentral).not.toHaveBeenCalled()
  })

  it('requires the original platform identity for a re-keyed peer after permission restoration', async () => {
    const { bridge, fresh, central, serviceUuid } = fixture([denied, on])
    fresh.peripheral.key = '85'
    const receipt = await executeHarnessPlan(plan(), bridge, ios)
    expect(receipt.verdict).toBe('passed')
    expect(central.beginDeviceQuery).toHaveBeenCalledWith('connected', [serviceUuid])
    expect(central.beginAdoptPlatform).toHaveBeenCalledWith('private-id')
    expect(receipt.steps[2].observed).toMatchObject({ link: '85', adapter: [denied, on], differentConnection: true })
    expect(JSON.stringify(receipt)).not.toContain('private-id')
  })

  it.each([[on], [on, off], [denied, { ...on, connectionAuthorization: 'denied' }]])(
    'fails closed on incomplete adapter evidence starting with %j', async (...events) => {
      const { bridge, fresh, central, observation } = fixture(events)
      const receipt = await executeHarnessPlan(plan(), bridge, ios)
      expect(receipt.failure).toContain('adapter timeout')
      expect(receipt.steps[2].observed).toEqual({ phase: 'recover', terminal: 'unrequested', adapter: events })
      expect(fresh.peripheral.beginConnect).not.toHaveBeenCalled()
      expect(observation.detach).toHaveBeenCalledTimes(1)
      expect(central.close).toHaveBeenCalledTimes(1)
    },
  )

  it.each(['terminal', 'peer', 'generation', 'bytes', 'close'])('rejects invalid %s evidence', async fault => {
    const { bridge, first, fresh, central } = fixture()
    if (fault === 'terminal') first.connection.awaitEnd.mockResolvedValue({ reason: 'ownerClosed' })
    if (fault === 'peer') first.peripheral.samePeripheral.mockReturnValue(false)
    if (fault === 'generation') first.connection.sameConnection.mockReturnValue(true)
    if (fault === 'bytes') fresh.beginRead.mockReturnValue({ wait: jest.fn().mockResolvedValue(Uint8Array.of(0)) })
    if (fault === 'close') central.close.mockRejectedValue(new Error('residual resources'))
    const receipt = await executeHarnessPlan(plan(), bridge, ios)
    expect(receipt.verdict).toBe('failed')
    expect(receipt.steps.at(-1)?.observed?.phase).toBe(fault === 'close' ? 'close' : 'recover')
    expect(receipt.steps.at(-1)?.observed).not.toHaveProperty('zero')
    if (fault === 'peer' || fault === 'terminal') expect(fresh.peripheral.beginConnect).not.toHaveBeenCalled()
    if (fault === 'generation' || fault === 'bytes') expect(fresh.connection.beginDisconnect).toHaveBeenCalled()
    expect(central.close).toHaveBeenCalled()
    expect(createCentral).toHaveBeenCalledTimes(1)
  })

  it('cleans up the active link and cursor when the host does not ACK', async () => {
    jest.useFakeTimers()
    const { bridge, first, central, observation } = fixture()
    bridge.exists = async () => false
    const result = executeHarnessPlan(plan(), bridge, ios)
    await jest.advanceTimersByTimeAsync(150_000)
    const receipt = await result
    expect(receipt.failure).toContain('timed out after 150000ms')
    expect(observation.detach).toHaveBeenCalledTimes(1)
    expect(first.connection.beginDisconnect).toHaveBeenCalledTimes(1)
    expect(central.close).toHaveBeenCalledTimes(1)
    expect(bridge.files.size).toBe(0)
  })

  it('refuses Android and malformed plans before opening an owner', async () => {
    const { bridge } = fixture()
    const invalid = plan()
    invalid.steps[1].action = 'publish'
    expect((await executeHarnessPlan(invalid, bridge, ios)).verdict).toBe('failed')
    expect((await executeHarnessPlan(plan(), bridge, { platformOS: 'android' })).verdict).toBe('failed')
    expect(createCentral).not.toHaveBeenCalled()
    expect(bridge.files.size).toBe(0)
  })

  it('consumes the plan before handoff so a relaunched watcher cannot recreate the owner', async () => {
    jest.useFakeTimers()
    const { bridge } = fixture()
    bridge.exists = async () => false
    await bridge.writeText('bleng-scene.json', JSON.stringify(plan()))
    const stop = startSceneWatcher(bridge)
    await jest.advanceTimersByTimeAsync(150)
    stop()
    expect(bridge.files.has(req)).toBe(true)
    expect(bridge.files.has('bleng-scene.json')).toBe(false)
    const stopAgain = startSceneWatcher(bridge)
    await jest.advanceTimersByTimeAsync(150)
    stopAgain()
    expect(createCentral).toHaveBeenCalledTimes(1)
    bridge.exists = async path => bridge.files.has(path)
    await jest.advanceTimersByTimeAsync(50)
    expect(bridge.files.has(receiptFileName('loss-1'))).toBe(true)
  })
})

describe('durable scene claims', () => {
  const claim = 'bleng-scene-claim.txt'
  const file = 'bleng-scene.json'
  const plan = (run_id?: string) => JSON.stringify({ scene: 'scan', run_id, steps: [] })

  beforeEach(() => { jest.useFakeTimers() })
  afterEach(() => { jest.useRealTimers() })

  async function poll(bridge: MemorySceneBridge) {
    const stop = startSceneWatcher(bridge)
    try {
      await jest.advanceTimersByTimeAsync(100)
    } finally {
      stop()
    }
  }

  it('skips a crashed run on restart and preserves a successor delivered with the receipt', async () => {
    const bridge = new MemorySceneBridge()
    bridge.files.set(file, plan('abandoned'))
    bridge.files.set(claim, 'abandoned')
    const remove = jest.spyOn(bridge, 'deletePath')
    await poll(bridge)
    expect(remove).not.toHaveBeenCalledWith('handoff')
    expect(bridge.files.has(receiptFileName('abandoned'))).toBe(false)

    bridge.files.set(file, plan('next'))
    const write = bridge.writeText.bind(bridge)
    bridge.writeText = async (path, content) => {
      await write(path, content)
      if (path === receiptFileName('next')) bridge.files.set(file, plan('successor'))
    }
    await poll(bridge)
    expect(bridge.files.get(claim)).toBe('next')
    expect(bridge.files.get(file)).toBe(plan('successor'))
    await poll(bridge)
    expect(bridge.files.get(claim)).toBe('successor')
    expect(JSON.parse(bridge.files.get(receiptFileName('successor'))!).verdict).toBe('passed')
    bridge.files.set(file, plan('next'))
    await poll(bridge)
    expect(bridge.files.get(claim)).toBe('successor')
    expect(bridge.files.has(file)).toBe(false)
    bridge.files.set(file, plan())
    await poll(bridge)
    expect(bridge.files.has(receiptFileName())).toBe(true)
    expect(bridge.files.get(claim)).toBe('successor')
  })

  it('reports failed claim persistence before touching the harness', async () => {
    const bridge = new MemorySceneBridge()
    bridge.files.set(file, plan('blocked'))
    jest.spyOn(bridge, 'writeText').mockRejectedValueOnce(new Error('disk full'))
    const remove = jest.spyOn(bridge, 'deletePath')
    await poll(bridge)
    expect(remove).not.toHaveBeenCalledWith('handoff')
    expect(JSON.parse(bridge.files.get(receiptFileName('blocked'))!)).toMatchObject({
      verdict: 'plan-error', run_id: 'blocked', failure: expect.stringContaining('disk full'),
    })
  })

  it('rejects unsafe run_id in watcher and fails closed when surface reset times out', async () => {
    const bridge = new MemorySceneBridge()
    bridge.files.set(file, plan('../escape'))
    await poll(bridge)
    expect(bridge.files.has(file)).toBe(false)
    expect(JSON.parse(bridge.files.get(receiptFileName())!)).toMatchObject({
      verdict: 'plan-error',
      failure: expect.stringContaining('run_id must be a safe non-empty filename token'),
    })

    setHarnessResetHandler(() => {
      // Simulate a broken/stuck remount that never calls notifyHarnessEpochMounted.
    })
    try {
      const pending = executeHarnessPlan({ scene: 'stuck-reset', steps: [] }, new MemorySceneBridge())
      await jest.advanceTimersByTimeAsync(5_500)
      const stuck = await pending
      expect(stuck.verdict).toBe('failed')
      expect(stuck.failure).toContain('reset')
    } finally {
      setHarnessResetHandler(undefined)
    }
  })
})

it.each([false, true])('leaves gates readable without polling and cleans only the command (sequenced=%s)', async sequenced => {
  const bridge = new MemorySceneBridge()
  const gates = ['subscription-enabled', 'connected', 'subscription-disabled']
  const req = sequenced ? 'handoff/004-publish.req' : 'handoff/publish'
  const ack = sequenced ? 'handoff/004-publish.ack' : 'handoff/publish-applied'
  const write = bridge.writeText.bind(bridge)
  bridge.writeText = async (path, content) => {
    await write(path, content)
    if (path === req) await write(ack, 'ready\n')
  }
  const polls = jest.spyOn(bridge, 'exists')
  const receipt = await executeHarnessPlan({
    scene: 'handoffs', run_id: 'gates', sequenced_handoffs: sequenced,
    steps: [...gates, 'publish'].map(action => ({ op: 'handoff', action, timeout_ms: 100 })),
  }, bridge, { resetBeforeRun: false })
  expect(receipt.verdict).toBe('passed')
  expect(polls.mock.calls).toEqual([[ack]])
  expect([...bridge.files.keys()]).toEqual(gates.map((action, i) =>
    sequenced ? `handoff/00${i + 1}-${action}.req` : `handoff/${action}`,
  ))
  for (const body of bridge.files.values()) expect(JSON.parse(body)).toEqual({ run_id: 'gates' })
  await executeHarnessPlan({ scene: 'next', steps: [] }, bridge, { resetBeforeRun: false })
  expect(bridge.files.size).toBe(0)
})

it.each(['peer-withdraw', 'peer-return', 'connected-extra', '../publish', 'constructor'])(
  'rejects unsupported handoff %s before file IPC', async action => {
    const bridge = new MemorySceneBridge()
    const writes = jest.spyOn(bridge, 'writeText')
    const receipt = await executeHarnessPlan({
      scene: 'invalid', steps: [{ op: 'handoff', action, timeout_ms: 1 }],
    }, bridge, { resetBeforeRun: false })
    expect(receipt.verdict).toBe('failed')
    expect(receipt.failure).toContain('unsupported mobile handoff')
    expect(writes).not.toHaveBeenCalled()
  },
)

it('fails on missing command ACK and preserves the preceding gate', async () => {
  const bridge = new MemorySceneBridge()
  const receipt = await executeHarnessPlan({
    scene: 'missing-ack', sequenced_handoffs: true,
    steps: ['connected', 'withdraw'].map(action => ({ op: 'handoff', action, timeout_ms: 5 })),
  }, bridge, { resetBeforeRun: false })
  expect(receipt.verdict).toBe('failed')
  expect(receipt.failure).toContain('waiting for handoff/002-withdraw.ack')
  expect([...bridge.files.keys()]).toEqual(['handoff/001-connected.req'])
})

it('coalesces iOS [background, handoff(publish), activate] into one compound request', async () => {
  render(<App />)
  const bridge = new MemorySceneBridge()
  let writtenReq: string | undefined
  const origWrite = bridge.writeText.bind(bridge)
  bridge.writeText = async (path: string, content: string): Promise<void> => {
    await origWrite(path, content)
    if (path === 'handoff/001-background.req') {
      writtenReq = content
      await origWrite('handoff/001-background.ack', 'ready\n')
    }
  }

  const plan: HarnessPlan = {
    scene: 'background',
    run_id: 'bg-ios-1',
    sequenced_handoffs: true,
    steps: [
      { op: 'background', for: 15 },
      { op: 'handoff', action: 'publish' },
      { op: 'activate' },
    ],
  }

  const receipt = await executeHarnessPlan(plan, bridge, { platformOS: 'ios', resetBeforeRun: false })
  expect(receipt.verdict).toBe('passed')
  expect(receipt.driver).toBe('ios-scene-driver')
  expect(receipt.steps).toHaveLength(3)
  expect(writtenReq).toBeDefined()
  expect(JSON.parse(writtenReq!)).toEqual({
    seconds: 15,
    run_id: 'bg-ios-1',
    after_dwell: ['publish', 'activate'],
  })
})

it('skips host activate handoff while already foregrounded and deduplicates duplicate run_id plans', async () => {
  render(<App />)
  const bridge = new MemorySceneBridge()
  const handoffWrites: string[] = []
  const origWrite = bridge.writeText.bind(bridge)
  bridge.writeText = async (path: string, content: string): Promise<void> => {
    if (path.startsWith('handoff/')) handoffWrites.push(path)
    await origWrite(path, content)
  }

  const fgPlan: HarnessPlan = {
    scene: 'fg-activate',
    run_id: 'run-dedup-1',
    sequenced_handoffs: true,
    steps: [{ op: 'activate' }],
  }
  const receipt = await executeHarnessPlan(fgPlan, bridge, { platformOS: 'ios', resetBeforeRun: false })
  expect(receipt.verdict).toBe('passed')
  expect(handoffWrites).toEqual([])

  // Push the same run_id twice through the watcher; only the first executes.
  let runs = 0
  const watcherBridge = new MemorySceneBridge()
  const origWatcherWrite = watcherBridge.writeText.bind(watcherBridge)
  watcherBridge.writeText = async (path: string, content: string): Promise<void> => {
    if (path === receiptFileName('run-dedup-2')) runs += 1
    await origWatcherWrite(path, content)
  }
  const planJson = JSON.stringify({
    scene: 'dedup',
    run_id: 'run-dedup-2',
    sequenced_handoffs: true,
    steps: [{ op: 'activate' }],
  })
  await watcherBridge.writeText('bleng-scene.json', planJson)
  const stop = startSceneWatcher(watcherBridge)
  try {
    await new Promise(resolve => setTimeout(resolve, 250))
    expect(runs).toBe(1)
    // Simulate a retried devicectl copy re-landing the exact same run_id.
    await watcherBridge.writeText('bleng-scene.json', planJson)
    await new Promise(resolve => setTimeout(resolve, 250))
    expect(runs).toBe(1)
    expect(await watcherBridge.exists('bleng-scene.json')).toBe(false)
  } finally {
    stop()
  }
})

it.each(['.', 'run1.', '.run1'])('rejects leading or trailing dot run_id %j as plan-error without wedging the watcher', async badRunId => {
  render(<App />)
  const bridge = new MemorySceneBridge()
  const origWrite = bridge.writeText.bind(bridge)
  const origExists = bridge.exists.bind(bridge)
  // Mirror FormalReactNativeDelegate.mm refusing any path containing `..`.
  bridge.writeText = async (path: string, content: string): Promise<void> => {
    if (path.includes('..')) throw new Error(`E_PATH: unsafe path ${path}`)
    await origWrite(path, content)
  }
  bridge.exists = async (path: string): Promise<boolean> => {
    if (path.includes('..')) throw new Error(`E_PATH: unsafe path ${path}`)
    return origExists(path)
  }
  await bridge.writeText('bleng-scene.json', JSON.stringify({
    scene: 'dot-run-id',
    run_id: badRunId,
    steps: [{ op: 'activate' }],
  }))
  const stop = startSceneWatcher(bridge)
  try {
    await new Promise(resolve => setTimeout(resolve, 250))
    expect(await bridge.exists('bleng-scene.json')).toBe(false)
    const receiptText = await bridge.readText(receiptFileName())
    expect(receiptText).not.toBeNull()
    const receipt = JSON.parse(receiptText!)
    expect(receipt.verdict).toBe('plan-error')
    expect(receipt.failure).toContain('run_id')
  } finally {
    stop()
  }
})

it.each([
  { label: 'null step element', payload: { scene: 'bad-steps', run_id: 'bad-step-1', steps: [null] } },
  { label: 'string step element', payload: { scene: 'bad-steps', run_id: 'bad-step-2', steps: ['tap'] } },
  { label: 'non-string scene', payload: { scene: 123, run_id: 'bad-scene-1', steps: [] } },
])('rejects $label with plan-error before claiming or resetting', async ({ payload }) => {
  render(<App />)
  const bridge = new MemorySceneBridge()
  await bridge.writeText('bleng-scene.json', JSON.stringify(payload))
  const stop = startSceneWatcher(bridge)
  try {
    await new Promise(resolve => setTimeout(resolve, 250))
    expect(await bridge.exists('bleng-scene-claim.txt')).toBe(false)
    expect(await bridge.exists('bleng-scene.json')).toBe(false)
    const receiptText = await bridge.readText(receiptFileName(payload.run_id))
    expect(receiptText).not.toBeNull()
    const receipt = JSON.parse(receiptText!)
    expect(receipt.verdict).toBe('plan-error')
    expect(typeof receipt.scene).toBe('string')
  } finally {
    stop()
  }
})

it('preserves sealed receipts on duplicate malformed run_id and normalizes missing scene and invalid step_timeout_ms', async () => {
  render(<App />)
  const bridge = new MemorySceneBridge()

  // 1. Missing/null scene normalizes to 'unknown' and invalid step_timeout_ms falls back cleanly.
  const direct = await executeHarnessPlan(
    {
      scene: undefined as unknown as string,
      run_id: 'norm-1',
      step_timeout_ms: '5000' as unknown as number,
      steps: [{ op: 'wait', id: 'formal-host-title', exists: true }],
    },
    bridge,
    { platformOS: 'ios', resetBeforeRun: false },
  )
  expect(direct.verdict).toBe('passed')
  expect(direct.scene).toBe('unknown')

  // 2. Malformed plan reusing an already sealed run_id must NOT overwrite its receipt.
  await bridge.writeText(receiptFileName('sealed-1'), JSON.stringify({ verdict: 'passed', scene: 'ok' }))
  await bridge.writeText('bleng-scene.json', JSON.stringify({ scene: 123, run_id: 'sealed-1', steps: [null] }))
  const stop = startSceneWatcher(bridge)
  try {
    await new Promise(resolve => setTimeout(resolve, 250))
    expect(await bridge.exists('bleng-scene.json')).toBe(false)
    const preserved = JSON.parse((await bridge.readText(receiptFileName('sealed-1')))!)
    expect(preserved.verdict).toBe('passed')
  } finally {
    stop()
  }

  // 3. Overflowing `timeout: 1e306`, `for: Infinity`, and coalesced `timeout_ms: Infinity` cap/fallback
  //    to finite values instead of emitting `"seconds": null` or looping forever.
  const bridge3 = new MemorySceneBridge()
  let bgReq: string | undefined
  const origWrite3 = bridge3.writeText.bind(bridge3)
  bridge3.writeText = async (path: string, content: string): Promise<void> => {
    await origWrite3(path, content)
    if (path === 'handoff/001-background.req') {
      bgReq = content
      await origWrite3('handoff/001-background.ack', 'ok\n')
    }
  }
  const edgeReceipt = await executeHarnessPlan(
    {
      scene: 'edge-numeric',
      sequenced_handoffs: true,
      steps: [
        { op: 'wait', id: 'formal-host-title', exists: true, timeout: 1e306 },
        { op: 'background', for: Number.POSITIVE_INFINITY },
        { op: 'handoff', action: 'publish', timeout_ms: Number.POSITIVE_INFINITY },
        { op: 'still', id: 'formal-host-title', exists: true, for: 0.0001 },
      ],
    },
    bridge3,
    { platformOS: 'ios', resetBeforeRun: false },
  )
  expect(edgeReceipt.verdict).toBe('passed')
  expect(JSON.parse(bgReq!).seconds).toBe(3)
})
