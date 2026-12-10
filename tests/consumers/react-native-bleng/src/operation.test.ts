import type {
  AbortSignalLike,
  BlengCancelOutcome,
  BlengFailureInfo,
  BlengOperation,
  BlengOperationError as RaisedOperationError,
} from '@blengine/react-native-bleng'

// This file is about a pure-JS layer, so the react-native boundary is stubbed the same way
// `EngineBinding.test.ts` does it: the real package source is loaded, nothing native is.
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
const {
  BlengOperationError,
  DEFAULT_OPERATION_TIMEOUT_MS,
  isBlengError,
  isBlengTimeout,
  run,
} = jest.requireActual<typeof import('@blengine/react-native-bleng')>('@blengine/react-native-bleng')

const cancelled: BlengFailureInfo = {
  domain: 'operation',
  code: 'bleng.cancelled',
  message: 'BLeng operation was cancelled',
}
const timeoutFailure: BlengFailureInfo = {
  domain: 'operation',
  code: 'bleng.timeout',
  message: 'operation timed out',
}
const unreadable: BlengFailureInfo = {
  domain: 'input',
  code: 'bleng.invalid_request.characteristic_not_readable',
  message: 'the characteristic is not readable',
}

function readOperation() {
  const wait = jest.fn<Promise<Uint8Array>, [number?]>()
  const cancel = jest.fn<Promise<BlengCancelOutcome>, []>()
  const operation: BlengOperation<Uint8Array> = {
    wait,
    cancel,
  }
  return { operation, wait, cancel }
}

/** A minimal, fully controllable `AbortSignal`; a real `AbortController.signal` fits the same shape. */
function fakeSignal(alreadyAborted = false) {
  const listeners = new Set<() => void>()
  const addEventListener = jest.fn((_type: 'abort', listener: () => void) => {
    listeners.add(listener)
  })
  const removeEventListener = jest.fn((_type: 'abort', listener: () => void) => {
    listeners.delete(listener)
  })
  const signal: AbortSignalLike = { aborted: alreadyAborted, addEventListener, removeEventListener }
  return {
    signal,
    addEventListener,
    removeEventListener,
    abort() {
      for (const listener of [...listeners]) listener()
      listeners.clear()
    },
  }
}

describe('BlengOperationError & type guards', () => {
  it('carries the native failure unchanged, with `code` as the control-flow field', () => {
    const error = new BlengOperationError(unreadable)
    expect(isBlengError(error)).toBe(true)
    expect(isBlengTimeout(error)).toBe(false)
    expect(error.failure).toBe(unreadable)
    expect(error.code).toBe(unreadable.code)
    expect(error.domain).toBe('input')
    expect(error.message).toBe(unreadable.message)
    expect(error.isTimeout).toBe(false)
  })

  it('recognizes bleng.timeout through isBlengTimeout and error.isTimeout', () => {
    const error = new BlengOperationError(timeoutFailure)
    expect(isBlengError(error)).toBe(true)
    expect(isBlengTimeout(error)).toBe(true)
    expect(error.isTimeout).toBe(true)
    expect(isBlengError(new Error('other'))).toBe(false)
    expect(isBlengTimeout(new Error('other'))).toBe(false)
    expect(isBlengTimeout(null)).toBe(false)
  })
})

describe('run', () => {
  it('waits for the operation with the declared timeoutMs or delegates default', async () => {
    const { operation, wait } = readOperation()
    wait.mockResolvedValue(new Uint8Array([7]))

    await expect(run(operation, { timeoutMs: 5_000 })).resolves.toEqual(new Uint8Array([7]))
    expect(wait).toHaveBeenCalledWith(5_000)

    await expect(run(operation)).resolves.toEqual(new Uint8Array([7]))
    expect(wait).toHaveBeenLastCalledWith(undefined)
    expect(DEFAULT_OPERATION_TIMEOUT_MS).toBe(10_000)
  })

  it('rejects with BlengOperationError when the operation wait rejects', async () => {
    const { operation, wait } = readOperation()
    wait.mockRejectedValue(new BlengOperationError(cancelled))

    let raised: unknown
    try {
      await run(operation, { timeoutMs: 1_000 })
    } catch (error) {
      raised = error
    }
    expect(raised).toBeInstanceOf(BlengOperationError)
    expect((raised as RaisedOperationError).code).toBe('bleng.cancelled')
  })

  it('does not cancel when the returned promise is ignored', () => {
    const { operation, wait, cancel } = readOperation()
    wait.mockReturnValue(new Promise(() => {}))

    void run(operation, { timeoutMs: 30_000 })

    expect(cancel).not.toHaveBeenCalled()
  })

  it('aborting submits operation.cancel() but leaves settlement to native', async () => {
    const { operation, wait, cancel } = readOperation()
    cancel.mockResolvedValue('requested')
    let finish!: (value: Uint8Array) => void
    wait.mockReturnValue(new Promise((resolve) => { finish = resolve }))
    const controller = fakeSignal()

    const settled = run(operation, { timeoutMs: 5_000, signal: controller.signal })
    controller.abort()

    expect(cancel).toHaveBeenCalledTimes(1)
    // Abort is a request, not rollback: `run` still settles from the native outcome.
    finish(new Uint8Array([9]))
    await expect(settled).resolves.toEqual(new Uint8Array([9]))
    expect(controller.removeEventListener).toHaveBeenCalledTimes(1)
  })

  it('submits cancel immediately for an already-aborted signal', () => {
    const { operation, wait, cancel } = readOperation()
    cancel.mockResolvedValue('requested')
    wait.mockReturnValue(new Promise(() => {}))
    const controller = fakeSignal(true)

    void run(operation, { timeoutMs: 5_000, signal: controller.signal })

    expect(cancel).toHaveBeenCalledTimes(1)
    expect(controller.addEventListener).not.toHaveBeenCalled()
  })

  it('detaches the abort listener once the operation settles', async () => {
    const { operation, wait, cancel } = readOperation()
    wait.mockResolvedValue(new Uint8Array([1]))
    const controller = fakeSignal()

    await run(operation, { timeoutMs: 5_000, signal: controller.signal })

    expect(controller.removeEventListener).toHaveBeenCalledTimes(1)
    expect(cancel).not.toHaveBeenCalled()
  })

  it('rejects invalid timeoutMs before calling operation.wait', async () => {
    const { operation, wait } = readOperation()
    for (const budget of [0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, 86_400_001]) {
      await expect(run(operation, { timeoutMs: budget })).rejects.toMatchObject({
        domain: 'input',
        code: 'invalid_timeout',
      })
    }
    expect(wait).not.toHaveBeenCalled()
  })
})
