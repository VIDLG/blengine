// The package barrel imports the Nitro bridge at module load. Only the native boundaries are
// stubbed; `watchAdapter` / `watchEnd` are the real pure-JS loops.
const reactNativeMock = {
  Platform: { OS: 'ios' },
  TurboModuleRegistry: { getEnforcing: jest.fn() },
}
const nitroMock = { NitroModules: { createHybridObject: jest.fn() } }
const resolveModule = (require as typeof require & {
  resolve(name: string, options?: { paths: string[] }): string
}).resolve
const { dirname } = require('node:path') as { dirname(path: string): string }
const consumerDirectory = dirname(resolveModule('../package.json'))
const packageSourceDirectory = dirname(resolveModule('@blengine/react-native-bleng'))
for (const directory of [consumerDirectory, packageSourceDirectory]) {
  jest.doMock(resolveModule('react-native', { paths: [directory] }), () => reactNativeMock)
  jest.doMock(resolveModule('react-native-nitro-modules', { paths: [directory] }), () => nitroMock)
}
const { watchAdapter, watchEnd } = jest.requireActual<typeof import('@blengine/react-native-bleng')>(
  '@blengine/react-native-bleng',
)

type FailureEvent = { failure: { domain: string; code: string; message: string } }
type AdapterEvent =
  | { snapshot: { state: string } }
  | { ended: { reason: string } }
  | FailureEvent
type EndEvent = { ended: { reason: string } } | FailureEvent

function adapterLane(events: AdapterEvent[], hangWhenExhausted = false) {
  let index = 0
  return {
    nextEvent: jest.fn(async (_timeoutMs: number): Promise<AdapterEvent> => {
      const next = events[index]
      index += 1
      if (next !== undefined) {
        return next
      }
      if (hangWhenExhausted) {
        return new Promise<AdapterEvent>(() => {})
      }
      return { ended: { reason: 'exhausted' } }
    }),
  }
}

function endLane(events: EndEvent[]) {
  let index = 0
  return {
    awaitEnd: jest.fn(async (_timeoutMs: number): Promise<EndEvent> => {
      const next = events[index]
      index += 1
      return next ?? { ended: { reason: 'exhausted' } }
    }),
  }
}

async function flush(): Promise<void> {
  for (let turn = 0; turn < 8; turn += 1) {
    await new Promise((resolve) => setTimeout(resolve, 0))
  }
}

function idle(): FailureEvent {
  return { failure: { domain: 'delivery', code: 'bleng.timeout', message: 'idle' } }
}

function centralWith(submission: unknown) {
  return {
    beginAdapterObservation: () => submission,
  } as unknown as Parameters<typeof watchAdapter>[0]
}

describe('watchAdapter', () => {
  it('filters idle timeouts and stops on the lane end', async () => {
    const lane = adapterLane([
      idle(),
      { snapshot: { state: 'powered_on' } },
      { ended: { reason: 'ownerClosed' } },
      { snapshot: { state: 'late' } },
    ])
    const seen: AdapterEvent[] = []
    const stop = await watchAdapter(centralWith({ adapterObservation: lane }), (event) =>
      seen.push(event),
    )
    await flush()
    expect(seen).toEqual([
      { snapshot: { state: 'powered_on' } },
      { ended: { reason: 'ownerClosed' } },
    ])
    stop()
  })

  it('delivers a submission failure and never pulls', async () => {
    const seen: AdapterEvent[] = []
    await watchAdapter(
      centralWith({
        failure: { domain: 'lifecycle', code: 'supervisor.busy', message: 'busy' },
      }),
      (event) => seen.push(event),
    )
    await flush()
    expect(seen).toEqual([
      { failure: { domain: 'lifecycle', code: 'supervisor.busy', message: 'busy' } },
    ])
  })

  it('stops pulling when the unsubscribe is called', async () => {
    const lane = adapterLane([idle(), idle(), { snapshot: { state: 'powered_on' } }], true)
    const stop = await watchAdapter(centralWith({ adapterObservation: lane }), () => {})
    stop()
    const calls = lane.nextEvent.mock.calls.length
    await flush()
    expect(lane.nextEvent.mock.calls.length).toBe(calls)
  })
})

describe('watchEnd', () => {
  it('retries idle and delivers the retained end once', async () => {
    const lane = endLane([
      { failure: { domain: 'delivery', code: 'bleng.timeout', message: 'idle' } },
      { ended: { reason: 'unrequested' } },
      { ended: { reason: 'again' } },
    ])
    const seen: EndEvent[] = []
    const stop = await watchEnd(lane as unknown as Parameters<typeof watchEnd>[0], (event) =>
      seen.push(event),
    )
    await flush()
    expect(seen).toEqual([{ ended: { reason: 'unrequested' } }])
    stop()
  })
})

// This file deliberately uses no static imports: the native boundaries must be resolved and
// stubbed before the package barrel is required. `export {}` keeps it a module, so its fixture
// names cannot collide with the sibling `share.test.ts` in the project-wide type check.
export {}
