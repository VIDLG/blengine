import React from 'react'
import { act, render } from '@testing-library/react-native'
import { createBlengCentral } from '@blengine/react-native-bleng'
import type { BlengAdapterSnapshot, BlengCentral } from '@blengine/react-native-bleng'
import App from './App'
import { clearHarnessRegistry } from './sceneHarnessRegistry'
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
