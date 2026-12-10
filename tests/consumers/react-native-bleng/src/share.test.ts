// The package barrel imports react-native at module load. Only that boundary is
// stubbed; `shareLane` itself is the real pure-JS implementation.
const reactNativeMock = {
  Platform: { OS: 'ios' },
  TurboModuleRegistry: { getEnforcing: jest.fn() },
}
const resolveModule = (require as typeof require & {
  resolve(name: string, options?: { paths: string[] }): string
}).resolve
const { dirname } = require('node:path') as { dirname(path: string): string }
const consumerDirectory = dirname(resolveModule('../package.json'))
const packageSourceDirectory = dirname(resolveModule('@blengine/react-native-bleng'))
for (const directory of [consumerDirectory, packageSourceDirectory]) {
  jest.doMock(resolveModule('react-native', { paths: [directory] }), () => reactNativeMock)
}
const { BlengOperationError, shareLane } = jest.requireActual<
  typeof import('@blengine/react-native-bleng')
>('@blengine/react-native-bleng')

type LaneEvent =
  | { kind: 'value'; value: number }
  | { kind: 'ended'; ended: { reason: string } }

type LaneStep = { ok: LaneEvent } | { err: Error }

function laneWith(steps: LaneStep[], hangWhenExhausted = false) {
  let index = 0
  return {
    nextEvent: jest.fn(async (_timeoutMs?: number): Promise<LaneEvent> => {
      const next = steps[index]
      index += 1
      if (next !== undefined) {
        if ('err' in next) throw next.err
        return next.ok
      }
      if (hangWhenExhausted) {
        return new Promise<LaneEvent>(() => {})
      }
      return { kind: 'ended', ended: { reason: 'exhausted' } }
    }),
  }
}

async function flush(): Promise<void> {
  for (let turn = 0; turn < 8; turn += 1) {
    await new Promise((resolve) => setTimeout(resolve, 0))
  }
}

describe('shareLane', () => {
  it('keeps one pull loop and fans every event out to every subscriber', async () => {
    const lane = laneWith([
      { ok: { kind: 'value', value: 1 } },
      { ok: { kind: 'value', value: 2 } },
      { ok: { kind: 'ended', ended: { reason: 'requested' } } },
    ])
    const shared = shareLane(lane, { timeoutMs: 10 })
    const first: LaneEvent[] = []
    const second: LaneEvent[] = []
    shared.subscribe((event) => first.push(event))
    shared.subscribe((event) => second.push(event))

    await flush()

    expect(lane.nextEvent).toHaveBeenCalledTimes(3)
    expect(first).toEqual([
      { kind: 'value', value: 1 },
      { kind: 'value', value: 2 },
      { kind: 'ended', ended: { reason: 'requested' } },
    ])
    expect(second).toEqual(first)
  })

  it('retries idle timeouts without delivering them as events', async () => {
    const lane = laneWith([
      {
        err: new BlengOperationError({
          domain: 'delivery',
          code: 'bleng.timeout',
          message: 'idle',
        }),
      },
      { ok: { kind: 'value', value: 1 } },
      { ok: { kind: 'ended', ended: { reason: 'requested' } } },
    ])
    const shared = shareLane(lane, { timeoutMs: 10 })
    const seen: LaneEvent[] = []
    shared.subscribe((event) => seen.push(event))

    await flush()

    expect(seen).toEqual([
      { kind: 'value', value: 1 },
      { kind: 'ended', ended: { reason: 'requested' } },
    ])
  })

  it('replays a retained terminal to a late subscriber', async () => {
    const lane = laneWith([
      { ok: { kind: 'value', value: 1 } },
      { ok: { kind: 'ended', ended: { reason: 'requested' } } },
    ])
    const shared = shareLane(lane, { timeoutMs: 10 })
    const late = jest.fn()

    await flush()
    shared.subscribe(late)

    expect(late).toHaveBeenCalledTimes(1)
    expect(late).toHaveBeenCalledWith({ kind: 'ended', ended: { reason: 'requested' } })
  })

  it('stops pulling after close without claiming cancellation', async () => {
    const lane = laneWith(
      [{ ok: { kind: 'value', value: 1 } }, { ok: { kind: 'value', value: 2 } }],
      true,
    )
    const shared = shareLane(lane, { timeoutMs: 10 })
    const seen: LaneEvent[] = []
    shared.subscribe((event) => seen.push(event))
    await flush()
    const pulls = lane.nextEvent.mock.calls.length

    shared.close()
    await flush()

    expect(lane.nextEvent.mock.calls.length).toBe(pulls)
    expect(seen).toEqual([
      { kind: 'value', value: 1 },
      { kind: 'value', value: 2 },
    ])
  })
})

export {}
