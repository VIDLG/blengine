import type { BlengAdapterEvent, BlengEnd } from '@blengine/react-native-bleng'

// The package barrel imports react-native at module load. Only that boundary is
// stubbed; `watchAdapter` / `watchEnd` are the real pure-JS loops.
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
const { BlengOperationError, watchAdapter, watchEnd } = jest.requireActual<
  typeof import('@blengine/react-native-bleng')
>('@blengine/react-native-bleng')

type Step<T> = { ok: T } | { err: Error }

function idle(): Error {
  return new BlengOperationError({ domain: 'delivery', code: 'bleng.timeout', message: 'idle' })
}

function adapterLane(steps: Step<BlengAdapterEvent>[], hangWhenExhausted = false) {
  let index = 0
  return {
    nextEvent: jest.fn(async (_timeoutMs?: number): Promise<BlengAdapterEvent> => {
      const next = steps[index]
      index += 1
      if (next !== undefined) {
        if ('err' in next) throw next.err
        return next.ok
      }
      if (hangWhenExhausted) {
        return new Promise<BlengAdapterEvent>(() => {})
      }
      return { kind: 'ended', ended: { reason: 'detached' } }
    }),
    detach: jest.fn(),
  }
}

function endLane(steps: Step<BlengEnd>[]) {
  let index = 0
  return {
    awaitEnd: jest.fn(async (_timeoutMs?: number): Promise<BlengEnd> => {
      const next = steps[index]
      index += 1
      if (next !== undefined) {
        if ('err' in next) throw next.err
        return next.ok
      }
      return { reason: 'ownerClosed' }
    }),
  }
}

async function flush(): Promise<void> {
  for (let turn = 0; turn < 8; turn += 1) {
    await new Promise((resolve) => setTimeout(resolve, 0))
  }
}

function centralWith(beginAdapterObservation: () => unknown) {
  return {
    beginAdapterObservation,
  } as unknown as Parameters<typeof watchAdapter>[0]
}

const poweredOn: BlengAdapterEvent = {
  kind: 'snapshot',
  snapshot: {
    state: 'poweredOn',
    scanAuthorization: 'authorized',
    connectionAuthorization: 'authorized',
  },
}

describe('watchAdapter', () => {
  it('filters idle timeouts and stops on the lane end', async () => {
    const lane = adapterLane([
      { err: idle() },
      { ok: poweredOn },
      { ok: { kind: 'ended', ended: { reason: 'ownerClosed' } } },
      { ok: poweredOn },
    ])
    const seen: BlengAdapterEvent[] = []
    const stop = watchAdapter(centralWith(() => lane), (event) => seen.push(event))
    await flush()
    expect(seen).toEqual([
      poweredOn,
      { kind: 'ended', ended: { reason: 'ownerClosed' } },
    ])
    stop()
  })

  it('forwards a submission error to onError and never pulls', async () => {
    const busy = new BlengOperationError({
      domain: 'lifecycle',
      code: 'central.busy',
      message: 'busy',
    })
    const errors: unknown[] = []
    const stop = watchAdapter(
      centralWith(() => {
        throw busy
      }),
      () => {},
      (err) => errors.push(err),
    )
    await flush()
    expect(errors).toEqual([busy])
    stop()
  })

  it('stops pulling when the unsubscribe is called', async () => {
    const lane = adapterLane([{ err: idle() }, { err: idle() }, { ok: poweredOn }], true)
    const stop = watchAdapter(centralWith(() => lane), () => {})
    stop()
    const calls = lane.nextEvent.mock.calls.length
    await flush()
    expect(lane.nextEvent.mock.calls.length).toBe(calls)
    expect(lane.detach).toHaveBeenCalledTimes(1)
  })
})

describe('watchEnd', () => {
  it('retries idle and delivers the retained end once', async () => {
    const lane = endLane([
      { err: idle() },
      { ok: { reason: 'unrequested' } },
      { ok: { reason: 'requested' } },
    ])
    const seen: BlengEnd[] = []
    const stop = watchEnd(lane as unknown as Parameters<typeof watchEnd>[0], (ended) =>
      seen.push(ended),
    )
    await flush()
    expect(seen).toEqual([{ reason: 'unrequested' }])
    stop()
  })

  it('shares one awaitEnd pull across rapid unsubscribe and resubscribe without pull_busy', async () => {
    let resolveEnd: ((end: BlengEnd) => void) | undefined
    let activePulls = 0
    const lane = {
      awaitEnd: jest.fn(
        () =>
          new Promise<BlengEnd>((resolve, reject) => {
            if (activePulls > 0) {
              reject(
                new BlengOperationError({
                  domain: 'delivery',
                  code: 'delivery.pull_busy',
                  message: 'pull busy',
                }),
              )
              return
            }
            activePulls += 1
            resolveEnd = (ended) => {
              activePulls -= 1
              resolve(ended)
            }
          }),
      ),
    } as unknown as Parameters<typeof watchEnd>[0]
    const firstSeen: BlengEnd[] = []
    const secondSeen: BlengEnd[] = []
    const errors: unknown[] = []
    const stopFirst = watchEnd(lane, (e) => firstSeen.push(e), (err) => errors.push(err))
    stopFirst()
    const stopSecond = watchEnd(lane, (e) => secondSeen.push(e), (err) => errors.push(err))
    resolveEnd?.({ reason: 'unrequested' })
    await flush()
    expect(errors).toEqual([])
    expect(firstSeen).toEqual([])
    expect(secondSeen).toEqual([{ reason: 'unrequested' }])
    stopSecond()
  })

  it('does not poison future watchEnd calls after a transient error and honors re-entrant stop', async () => {
    const busy = new BlengOperationError({
      domain: 'delivery',
      code: 'delivery.pull_busy',
      message: 'busy',
    })
    const lane = endLane([{ err: busy }, { ok: { reason: 'requested' } }]) as unknown as Parameters<
      typeof watchEnd
    >[0]
    const errors: unknown[] = []
    watchEnd(lane, () => {}, (err) => errors.push(err))
    await flush()
    expect(errors).toEqual([busy])

    const seenFirst: BlengEnd[] = []
    const seenSecond: BlengEnd[] = []
    let stopSecond: (() => void) | undefined
    watchEnd(lane, (ended) => {
      seenFirst.push(ended)
      stopSecond?.()
    })
    stopSecond = watchEnd(lane, (ended) => seenSecond.push(ended))
    await flush()
    expect(seenFirst).toEqual([{ reason: 'requested' }])
    expect(seenSecond).toEqual([])
  })
})

export {}
