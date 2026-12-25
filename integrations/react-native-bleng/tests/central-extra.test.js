/* eslint-disable @typescript-eslint/no-var-requires */
/**
 * Pure-JS coverage of the ubrn facade's adapter, inventory and companion lanes.
 *
 * The generated modules are faked in full, so this file never loads the ubrn native image and
 * never requires a device. What is checked is the facade's projection, its throwing error model,
 * and its lifecycle behaviour.
 */

jest.mock('../src/generated/bleng_core', () => ({
  __esModule: true,
  default: { initialize: jest.fn() },
  AdapterState: {
    Unknown: 0,
    Resetting: 1,
    Unavailable: 2,
    PoweredOff: 3,
    PoweredOn: 4,
  },
  AuthorizationState: {
    NotRequired: 0,
    NotDetermined: 1,
    Denied: 2,
    Restricted: 3,
    Authorized: 4,
  },
  FailureDomain: {
    Input: 0,
    Submission: 1,
    Operation: 2,
    Observation: 3,
    Delivery: 4,
    Lifecycle: 5,
  },
  Platform: {
    Windows: 0,
    Android: 1,
    Apple: 2,
    Linux: 3,
    Test: 4,
  },
  CancelOutcome: {
    Requested: 0,
    AlreadyTerminal: 1,
    NotInFlight: 2,
    NotCancellable: 3,
    OwnerUnavailable: 4,
  },
  ConnectionEndReason: {
    Requested: 0,
    Unrequested: 1,
    OwnerClosed: 2,
  },
  DeviceQueryKind: {
    Connected: 0,
    Bonded: 1,
    Companion: 2,
  },
}))

jest.mock('../src/generated/bleng_ffi', () => {
  class Central {
    static nativeAndroid() {
      mockControl.configs.push(undefined)
      if (mockControl.constructError !== undefined) {
        throw mockControl.constructError
      }
      return mockControl.central
    }

    // The facade picks the platform constructor; both assemble the same owner shape.
    static nativeApple() {
      return Central.nativeAndroid()
    }
  }

  return {
    __esModule: true,
    default: { initialize: jest.fn() },
    Central,
    BlengFfiError_Tags: { Operation: 'Operation' },
    ForeignScanEndReason: {
      Requested: 0,
      SystemSuspended: 1,
      Failed: 2,
      OwnerClosed: 3,
      Overflow: 4,
    },
    ForeignStreamEndReason: {
      OwnerClosed: 0,
      Detached: 1,
    },
    ForeignAdapterObservation_Tags: {
      Snapshot: 'Snapshot',
      Ended: 'Ended',
    },
    ForeignCompanionPresenceObservation_Tags: {
      Presence: 'Presence',
      Ended: 'Ended',
    },
    CentralFfiError_Tags: {
      AlreadyStarted: 'AlreadyStarted',
      Closed: 'Closed',
      Busy: 'Busy',
      Timeout: 'Timeout',
      ResourcesNotZero: 'ResourcesNotZero',
      StartupCleanup: 'StartupCleanup',
      RetirementCleanup: 'RetirementCleanup',
      Platform: 'Platform',
    },
  }
})

// `mockControl` is referenced from the hoisted module factory above, so it must be defined here
// (jest's hoist transform allows the `mock` prefix) before `./central` is required below.
const mockControl = {
  configs: [],
  constructError: undefined,
  central: undefined,
}

const { NativeModules } = require('react-native')
const { createBlengCentral, BlengOperationError, isBlengTimeout, run } = require('@blengine/react-native-bleng')

async function createStartedCentral() {
  const central = createBlengCentral()
  await central.initialize()
  return central
}

const FAILURE = {
  domain: 1,
  code: 'bleng.dispatch_rejected.not_supported',
  message: 'The platform does not support this operation.',
}

const NOT_FOUND = {
  domain: 2,
  code: 'bleng.dispatch_rejected.not_found',
  message: 'The platform does not know that identity.',
}

const PROJECTED_FAILURE = {
  domain: 'submission',
  code: 'bleng.dispatch_rejected.not_supported',
  message: 'The platform does not support this operation.',
  platform: undefined,
}

const PROJECTED_NOT_FOUND = {
  domain: 'operation',
  code: 'bleng.dispatch_rejected.not_found',
  message: 'The platform does not know that identity.',
  platform: undefined,
}

const BRIDGE_FAILURE = {
  domain: 'delivery',
  code: 'bridge_failure',
  message: 'Native adapter bridge failed.',
}

const CENTRAL_CLOSED = {
  domain: 'lifecycle',
  code: 'central.closed',
  message: 'Central is closed; create and initialize a new owner to use the radio again.',
}

function ffiError(failure) {
  return { tag: 'Operation', inner: { failure } }
}

function expectBlengThrow(fn, failure) {
  let caught
  try {
    fn()
  } catch (error) {
    caught = error
  }
  expect(caught).toBeInstanceOf(BlengOperationError)
  expect(caught.failure).toEqual(failure)
}

const CANCEL_REQUESTED = 0

function makePeripheral() {
  return {
    key: () => 'peer-key',
    localName: () => 'Fixture',
    beginConnect: jest.fn(() => {
      throw ffiError(FAILURE)
    }),
    samePeripheral: jest.fn(() => true),
  }
}

function makeCentral(started, overrides = {}) {
  return {
    ownerId: jest.fn(() => 42n),
    start: jest.fn(async () => started),
    shutdownReceipt: jest.fn(async () => ({ ownerClosed: true })),
    ...overrides,
  }
}

function startedOwner() {
  return {
    adapterSnapshot: {
      state: 4,
      scanAuthorization: 4,
      connectionAuthorization: 4,
      name: 'LabPhone',
    },
  }
}

beforeEach(() => {
  mockControl.configs = []
  mockControl.constructError = undefined
  mockControl.central = makeCentral(startedOwner())
  NativeModules.NativeBlengBridge = {
    install: jest.fn(() => {
      global.NativeBlengCore = {}
      global.NativeBlengFfi = {}
      return 30
    }),
    hold: jest.fn(() => true),
    retire: jest.fn(),
  }
  delete global.__blengValidatedContract
})

describe('initialize', () => {
  it('answers with the snapshot the owner was started with', async () => {
    const central = await createStartedCentral()

    await expect(central.initialize()).resolves.toEqual({
      state: 'poweredOn',
      scanAuthorization: 'authorized',
      connectionAuthorization: 'authorized',
      name: 'LabPhone',
    })
  })
})

describe('adapter observation', () => {
  it('projects the snapshot arm including resetting', async () => {
    const observation = {
      nextObservation: jest
        .fn()
        .mockResolvedValueOnce({
          tag: 'Snapshot',
          inner: {
            snapshot: {
              state: 3,
              scanAuthorization: 2,
              connectionAuthorization: 3,
              name: 'LabPhone',
            },
          },
        })
        .mockResolvedValueOnce({
          tag: 'Snapshot',
          inner: {
            snapshot: {
              state: 1,
              scanAuthorization: 4,
              connectionAuthorization: 4,
              name: 'LabPhone',
            },
          },
        }),
      detach: jest.fn(),
    }
    mockControl.central = makeCentral(startedOwner(), {
      beginObserveAdapter: jest.fn(() => observation),
    })

    const central = await createStartedCentral()
    const lane = central.beginAdapterObservation()

    await expect(lane.nextEvent(1_000)).resolves.toEqual({
      kind: 'snapshot',
      snapshot: {
        state: 'poweredOff',
        scanAuthorization: 'denied',
        connectionAuthorization: 'restricted',
        name: 'LabPhone',
      },
    })
    await expect(lane.nextEvent(1_000)).resolves.toEqual({
      kind: 'snapshot',
      snapshot: {
        state: 'resetting',
        scanAuthorization: 'authorized',
        connectionAuthorization: 'authorized',
        name: 'LabPhone',
      },
    })
  })

  it('projects both end reasons through the shared end vocabulary', async () => {
    const observation = {
      nextObservation: jest
        .fn()
        .mockResolvedValueOnce({ tag: 'Ended', inner: { reason: 0 } })
        .mockResolvedValueOnce({ tag: 'Ended', inner: { reason: 1 } }),
      detach: jest.fn(),
    }
    mockControl.central = makeCentral(startedOwner(), {
      beginObserveAdapter: jest.fn(() => observation),
    })

    const central = await createStartedCentral()
    const lane = central.beginAdapterObservation()

    await expect(lane.nextEvent(1_000)).resolves.toEqual({
      kind: 'ended',
      ended: { reason: 'ownerClosed' },
    })
    await expect(lane.nextEvent(1_000)).resolves.toEqual({
      kind: 'ended',
      ended: { reason: 'detached' },
    })
  })

  it('suppresses a late live snapshot after synchronous detach()', async () => {
    let resolvePull
    const observation = {
      nextObservation: jest.fn(
        () =>
          new Promise((resolve) => {
            resolvePull = resolve
          }),
      ),
      detach: jest.fn(),
    }
    mockControl.central = makeCentral(startedOwner(), {
      beginObserveAdapter: jest.fn(() => observation),
    })

    const central = await createStartedCentral()
    const lane = central.beginAdapterObservation()
    const pending = lane.nextEvent(1_000)
    lane.detach()
    resolvePull({
      tag: 'Snapshot',
      inner: {
        snapshot: {
          state: 4,
          scanAuthorization: 4,
          connectionAuthorization: 4,
          name: 'Late',
        },
      },
    })
    await expect(pending).resolves.toEqual({
      kind: 'ended',
      ended: { reason: 'detached' },
    })
    await expect(lane.nextEvent(1_000)).resolves.toEqual({
      kind: 'ended',
      ended: { reason: 'detached' },
    })
    expect(observation.nextObservation).toHaveBeenCalledTimes(1)
  })

  it('rejects with BlengOperationError on failure and fails closed on an unknown observation tag', async () => {
    const observation = {
      nextObservation: jest
        .fn()
        .mockRejectedValueOnce(ffiError(FAILURE))
        .mockResolvedValueOnce({ tag: 'Unexpected' }),
      detach: jest.fn(),
    }
    mockControl.central = makeCentral(startedOwner(), {
      beginObserveAdapter: jest.fn(() => observation),
    })

    const central = await createStartedCentral()
    const lane = central.beginAdapterObservation()

    await expect(lane.nextEvent(1_000)).rejects.toMatchObject({ failure: PROJECTED_FAILURE })
    await expect(lane.nextEvent(1_000)).rejects.toMatchObject({ failure: BRIDGE_FAILURE })
  })

  it('throws BlengOperationError for a refused submission', async () => {
    mockControl.central = makeCentral(startedOwner(), {
      beginObserveAdapter: jest.fn(() => {
        throw ffiError(FAILURE)
      }),
    })

    const central = await createStartedCentral()

    expectBlengThrow(() => central.beginAdapterObservation(), PROJECTED_FAILURE)
  })

  it('does not detach the pending pull when another iterator is refused', async () => {
    let finish
    const observation = {
      nextObservation: jest.fn(
        () =>
          new Promise((resolve) => {
            finish = resolve
          }),
      ),
      detach: jest.fn(),
    }
    mockControl.central = makeCentral(startedOwner(), {
      beginObserveAdapter: jest.fn(() => observation),
    })

    const central = await createStartedCentral()
    const lane = central.beginAdapterObservation()

    const first = lane.nextEvent(1_000)
    const other = lane.events({ timeoutMs: 1_000 })[Symbol.asyncIterator]()
    const refused = other.next()
    const closing = other.return()
    await expect(refused).rejects.toMatchObject({ code: 'delivery.pull_busy' })
    await expect(closing).resolves.toMatchObject({ done: true })
    expect(observation.detach).not.toHaveBeenCalled()
    expect(observation.nextObservation).toHaveBeenCalledTimes(1)

    finish({ tag: 'Ended', inner: { reason: 0 } })
    await expect(first).resolves.toEqual({ kind: 'ended', ended: { reason: 'ownerClosed' } })
  })

  it('validates and snapshots timeoutMs eagerly in events()', async () => {
    const observation = {
      nextObservation: jest.fn(async () => ({ tag: 'Ended', inner: { reason: 0 } })),
      detach: jest.fn(),
    }
    mockControl.central = makeCentral(startedOwner(), {
      beginObserveAdapter: jest.fn(() => observation),
    })

    const central = await createStartedCentral()
    const lane = central.beginAdapterObservation()

    expect(() => lane.events({ timeoutMs: 0 })).toThrow(/timeout/i)
    const opts = { timeoutMs: 1_234 }
    const iterable = lane.events(opts)
    opts.timeoutMs = 0
    const it = iterable[Symbol.asyncIterator]()
    await expect(it.next()).resolves.toMatchObject({
      done: false,
      value: { kind: 'ended', ended: { reason: 'ownerClosed' } },
    })
    expect(observation.nextObservation).toHaveBeenCalledWith(1_234)
  })
})

describe('device query', () => {
  const devices = [
    {
      key: 'key-connected',
      platformId: 'AA:BB:CC:DD:EE:FF',
      localName: 'Fixture',
      connected: true,
      bonded: false,
    },
  ]

  it('forwards each kind and projects the inventory', async () => {
    const query = {
      wait: jest.fn(async () => devices),
      cancel: jest.fn(async () => CANCEL_REQUESTED),
    }
    const nativeCentral = makeCentral(startedOwner(), {
      beginQueryDevices: jest.fn(() => query),
    })
    mockControl.central = nativeCentral

    const central = await createStartedCentral()

    for (const kind of ['connected', 'bonded', 'companion']) {
      const op = central.beginDeviceQuery(kind, ['fff00000'])
      await expect(op.wait(1_000)).resolves.toEqual([
        {
          key: 'key-connected',
          platformId: 'AA:BB:CC:DD:EE:FF',
          localName: 'Fixture',
          connected: true,
          bonded: false,
        },
      ])
      await expect(op.cancel()).resolves.toBe('requested')
    }

    const calls = nativeCentral.beginQueryDevices.mock.calls
    expect(calls.map((call) => call[0])).toEqual([0, 1, 2])
    expect(calls.map((call) => call[1])).toEqual([
      [{ value: 'fff00000' }],
      [{ value: 'fff00000' }],
      [{ value: 'fff00000' }],
    ])
    // The caller's array is copied so a later mutation cannot change the submitted request.
    expect(calls[0][1]).not.toBe(calls[1][1])
  })

  it('throws BlengOperationError for a refused query', async () => {
    mockControl.central = makeCentral(startedOwner(), {
      beginQueryDevices: jest.fn(() => {
        throw ffiError(FAILURE)
      }),
    })

    const central = await createStartedCentral()

    expectBlengThrow(() => central.beginDeviceQuery('companion', []), PROJECTED_FAILURE)
  })

  it('rejects wait with BlengOperationError on failure', async () => {
    const query = {
      wait: jest.fn(async () => {
        throw ffiError(FAILURE)
      }),
      cancel: jest.fn(async () => CANCEL_REQUESTED),
    }
    mockControl.central = makeCentral(startedOwner(), {
      beginQueryDevices: jest.fn(() => query),
    })

    const central = await createStartedCentral()
    const op = central.beginDeviceQuery('bonded', [])

    await expect(op.wait(1_000)).rejects.toMatchObject({ failure: PROJECTED_FAILURE })
  })
})

describe('shared facade contract', () => {
  const { timeoutMs, mtu, waitFailures, cancelOutcomes, pendingWait, afterTerminal } =
    require('../../../testkits/facade-contract.json')
  const { FailureDomain, Platform, CancelOutcome } = require('../src/generated/bleng_core')
  const nativeEnum = (values, name) => values[name[0].toUpperCase() + name.slice(1)]
  const invalidTimeouts = [...timeoutMs.invalid, null, NaN, Infinity, -Infinity]
  let connection, submit, wait, cancel

  beforeEach(async () => {
    wait = jest.fn().mockResolvedValue({ ...mtu.snapshot })
    cancel = jest.fn()
    submit = jest.fn(() => ({ wait, cancel }))
    const peripheral = makePeripheral()
    peripheral.beginConnect.mockReturnValue({
      wait: async () => ({ beginRequestMtu: submit }),
    })
    mockControl.central.adoptPeripheral = () => peripheral
    const central = await createStartedCentral()
    connection = await central.adoptPeripheral('peer-key').beginConnect().wait()
  })

  it('run validates before pre-abort and removes the listener after a deadline', async () => {
    const op = connection.beginRequestMtu(247)
    const aborted = new AbortController()
    aborted.abort()
    for (const ms of invalidTimeouts) {
      await expect(run(op, { timeoutMs: ms, signal: aborted.signal })).rejects.toMatchObject({
        failure: timeoutMs.failure,
      })
    }
    expect(wait).not.toHaveBeenCalled()
    expect(cancel).not.toHaveBeenCalled()

    const controller = new AbortController()
    const deadline = waitFailures.find((row) => row.isTimeout).failure
    wait.mockRejectedValueOnce(nativeFailure(deadline))
    await expect(run(op, { timeoutMs: 1, signal: controller.signal })).rejects.toMatchObject({
      failure: deadline,
    })
    controller.abort()
    expect(cancel).not.toHaveBeenCalled()
    await expect(op.wait(10)).resolves.toEqual(mtu.snapshot)
    expect(wait.mock.calls).toEqual([[1], [10]])
  })

  it.each(mtu.valid)('submits MTU %i and returns the negotiated snapshot', async (value) => {
    const op = connection.beginRequestMtu(value)
    expect(submit.mock.calls).toEqual([[value]])
    await expect(op.wait()).resolves.toEqual(mtu.snapshot)
    expect(wait.mock.calls).toEqual([[timeoutMs.default]])
  })

  it.each([...mtu.invalid, 23.5, NaN, Infinity, -Infinity, null])('rejects MTU %s before native', (value) => {
    expectBlengThrow(() => connection.beginRequestMtu(value), expect.objectContaining(mtu.failure))
    expect(submit).not.toHaveBeenCalled()
  })

  it.each(timeoutMs.valid)('forwards %i ms', async (ms) => {
    await expect(connection.beginRequestMtu(247).wait(ms)).resolves.toEqual(mtu.snapshot)
    expect(wait.mock.calls).toEqual([[ms]])
  })

  it.each(invalidTimeouts)('rejects %s ms without consuming the wait', async (ms) => {
    const op = connection.beginRequestMtu(247)
    const rejected = op.wait(ms)
    await expect(rejected).rejects.toBeInstanceOf(BlengOperationError)
    await expect(rejected).rejects.toMatchObject({ failure: timeoutMs.failure, isTimeout: false })
    expect(wait).not.toHaveBeenCalled()
    await expect(op.wait(10)).resolves.toEqual(mtu.snapshot)
    expect(wait.mock.calls).toEqual([[10]])
    expect(cancel).not.toHaveBeenCalled()
  })

  function nativeFailure(failure) {
    const { domain, code, message, platform } = failure
    return ffiError({
      domain: nativeEnum(FailureDomain, domain), code, message,
      platformDetails: platform && { ...platform, platform: nativeEnum(Platform, platform.platform) },
    })
  }

  it.each(waitFailures)('projects $failure.message', async ({ failure, isTimeout }) => {
    wait.mockRejectedValueOnce(nativeFailure(failure))
    const op = connection.beginRequestMtu(247)
    const error = await op.wait(1).catch((reason) => reason)
    expect(error).toBeInstanceOf(BlengOperationError)
    expect(error.failure).toEqual(failure)
    expect(isBlengTimeout(error)).toBe(isTimeout)
    if (isTimeout) await expect(op.wait(10)).resolves.toEqual(mtu.snapshot)
    expect(wait.mock.calls).toEqual(isTimeout ? [[1], [10]] : [[1]])
    expect(cancel).not.toHaveBeenCalled()
  })

  it.each(pendingWait)('keeps the pending wait independent of $receipt', async ({ receipt, terminalFailure }) => {
    let finish
    const terminal = new Promise((resolve, reject) => {
      finish = () => terminalFailure ? reject(nativeFailure(terminalFailure)) : resolve(mtu.snapshot)
    })
    wait.mockReturnValueOnce(terminal).mockRejectedValueOnce(nativeFailure(afterTerminal.ffi))
    cancel.mockResolvedValueOnce(nativeEnum(CancelOutcome, receipt))
    const op = connection.beginRequestMtu(247)
    const settled = jest.fn()
    const pending = op.wait(100).finally(settled)
    await expect(op.cancel()).resolves.toBe(receipt)
    expect(settled).not.toHaveBeenCalled()
    expect(wait.mock.calls).toEqual([[100]])
    finish()
    if (terminalFailure) {
      await expect(pending).rejects.toMatchObject({ failure: terminalFailure })
    } else {
      await expect(pending).resolves.toEqual(mtu.snapshot)
    }
    // The native operation, not the JS wrapper, owns terminal consumption.
    await expect(op.wait(200)).rejects.toMatchObject({ failure: afterTerminal.ffi })
    expect(wait.mock.calls).toEqual([[100], [200]])
    expect(cancel).toHaveBeenCalledTimes(1)
    expect(submit).toHaveBeenCalledTimes(1)
  })

  it.each(cancelOutcomes)('returns cancel receipt %s without waiting', async (outcome) => {
    cancel.mockResolvedValueOnce(nativeEnum(CancelOutcome, outcome))
    await expect(connection.beginRequestMtu(247).cancel()).resolves.toBe(outcome)
    expect(cancel).toHaveBeenCalledTimes(1)
    expect(wait).not.toHaveBeenCalled()
  })
})

describe('adoption', () => {
  it('adopts an inventory key as an owner-bound peripheral capability', async () => {
    const started = startedOwner()
    const peripheral = makePeripheral()
    const nativeCentral = makeCentral(started, {
      adoptPeripheral: jest.fn(() => peripheral),
    })
    mockControl.central = nativeCentral

    const central = await createStartedCentral()
    const adopted = central.adoptPeripheral('peer-key')

    expect(adopted.key).toBe('peer-key')
    expect(adopted.localName).toBe('Fixture')
    expect(nativeCentral.adoptPeripheral.mock.calls[0][0]).toBe('peer-key')
  })

  it('throws BlengOperationError for an unknown inventory key', async () => {
    const nativeCentral = makeCentral(startedOwner(), {
      adoptPeripheral: jest.fn(() => {
        throw ffiError(NOT_FOUND)
      }),
    })
    mockControl.central = nativeCentral

    const central = await createStartedCentral()

    expectBlengThrow(() => central.adoptPeripheral('missing'), PROJECTED_NOT_FOUND)
  })

  it('resolves a platform identity through wait and wraps the peripheral', async () => {
    const started = startedOwner()
    const peripheral = makePeripheral()
    const adoption = {
      wait: jest.fn(async () => peripheral),
      cancel: jest.fn(async () => CANCEL_REQUESTED),
    }
    const nativeCentral = makeCentral(started, {
      beginAdoptPlatform: jest.fn(() => adoption),
    })
    mockControl.central = nativeCentral

    const central = await createStartedCentral()
    const op = central.beginAdoptPlatform('AA:BB:CC:DD:EE:FF')

    const resolved = await op.wait(1_000)
    expect(resolved.key).toBe('peer-key')

    await expect(op.cancel()).resolves.toBe('requested')
    expect(nativeCentral.beginAdoptPlatform.mock.calls[0][0]).toBe('AA:BB:CC:DD:EE:FF')
  })

  it('rejects an unresolved platform identity as not_found', async () => {
    const adoption = {
      wait: jest.fn(async () => {
        throw ffiError(NOT_FOUND)
      }),
      cancel: jest.fn(async () => CANCEL_REQUESTED),
    }
    mockControl.central = makeCentral(startedOwner(), {
      beginAdoptPlatform: jest.fn(() => adoption),
    })

    const central = await createStartedCentral()
    const op = central.beginAdoptPlatform('missing')

    await expect(op.wait(1_000)).rejects.toMatchObject({ failure: PROJECTED_NOT_FOUND })
  })

  it('throws BlengOperationError for a refused platform-adopt submission', async () => {
    mockControl.central = makeCentral(startedOwner(), {
      beginAdoptPlatform: jest.fn(() => {
        throw ffiError(FAILURE)
      }),
    })

    const central = await createStartedCentral()

    expectBlengThrow(() => central.beginAdoptPlatform('AA:BB'), PROJECTED_FAILURE)
  })
})

describe('companion presence', () => {
  it('projects present, ended, failure and malformed observations', async () => {
    const presenceObservation = {
      nextObservation: jest
        .fn()
        .mockResolvedValueOnce({
          tag: 'Presence',
          inner: { presence: { present: true, key: 'key-1', localName: 'Fixture' } },
        })
        .mockResolvedValueOnce({
          tag: 'Presence',
          inner: { presence: { present: false, key: 'key-1' } },
        })
        .mockResolvedValueOnce({ tag: 'Ended', inner: { reason: 0 } })
        .mockResolvedValueOnce({ tag: 'Ended', inner: { reason: 1 } })
        .mockRejectedValueOnce(ffiError(FAILURE))
        .mockResolvedValueOnce({ tag: 'Unexpected' }),
      detach: jest.fn(),
    }
    mockControl.central = makeCentral(startedOwner(), {
      beginObserveCompanionPresence: jest.fn(() => presenceObservation),
    })

    const central = await createStartedCentral()
    const lane = central.beginCompanionPresence()

    await expect(lane.nextEvent(1_000)).resolves.toEqual({
      kind: 'presence',
      present: true,
      key: 'key-1',
      localName: 'Fixture',
    })
    await expect(lane.nextEvent(1_000)).resolves.toEqual({
      kind: 'presence',
      present: false,
      key: 'key-1',
    })
    await expect(lane.nextEvent(1_000)).resolves.toEqual({
      kind: 'ended',
      ended: { reason: 'ownerClosed' },
    })
    await expect(lane.nextEvent(1_000)).resolves.toEqual({
      kind: 'ended',
      ended: { reason: 'detached' },
    })
    await expect(lane.nextEvent(1_000)).rejects.toMatchObject({ failure: PROJECTED_FAILURE })
    await expect(lane.nextEvent(1_000)).rejects.toMatchObject({ failure: BRIDGE_FAILURE })
  })

  it('throws BlengOperationError for a refused submission', async () => {
    mockControl.central = makeCentral(startedOwner(), {
      beginObserveCompanionPresence: jest.fn(() => {
        throw ffiError(FAILURE)
      }),
    })

    const central = await createStartedCentral()

    expectBlengThrow(() => central.beginCompanionPresence(), PROJECTED_FAILURE)
  })

  it('does not detach the pending pull when another iterator is refused', async () => {
    let finish
    const presenceObservation = {
      nextObservation: jest.fn(
        () =>
          new Promise((resolve) => {
            finish = resolve
          }),
      ),
      detach: jest.fn(),
    }
    mockControl.central = makeCentral(startedOwner(), {
      beginObserveCompanionPresence: jest.fn(() => presenceObservation),
    })

    const central = await createStartedCentral()
    const lane = central.beginCompanionPresence()

    const first = lane.nextEvent(1_000)
    const other = lane.events({ timeoutMs: 1_000 })[Symbol.asyncIterator]()
    const refused = other.next()
    const closing = other.return()
    await expect(refused).rejects.toMatchObject({ code: 'delivery.pull_busy' })
    await expect(closing).resolves.toMatchObject({ done: true })
    expect(presenceObservation.detach).not.toHaveBeenCalled()
    expect(presenceObservation.nextObservation).toHaveBeenCalledTimes(1)

    finish({ tag: 'Ended', inner: { reason: 0 } })
    await expect(first).resolves.toEqual({ kind: 'ended', ended: { reason: 'ownerClosed' } })
  })

  it('validates and snapshots timeoutMs eagerly in events()', async () => {
    const presenceObservation = {
      nextObservation: jest.fn(async () => ({ tag: 'Ended', inner: { reason: 0 } })),
      detach: jest.fn(),
    }
    mockControl.central = makeCentral(startedOwner(), {
      beginObserveCompanionPresence: jest.fn(() => presenceObservation),
    })

    const central = await createStartedCentral()
    const lane = central.beginCompanionPresence()

    expect(() => lane.events({ timeoutMs: 0 })).toThrow(/timeout/i)
    const opts = { timeoutMs: 2_345 }
    const iterable = lane.events(opts)
    opts.timeoutMs = 0
    const it = iterable[Symbol.asyncIterator]()
    await expect(it.next()).resolves.toMatchObject({
      done: false,
      value: { kind: 'ended', ended: { reason: 'ownerClosed' } },
    })
    expect(presenceObservation.nextObservation).toHaveBeenCalledWith(2_345)
  })
})

describe('submission errors', () => {
  it('throws central.closed for every lane after close', async () => {
    const central = await createStartedCentral()
    await expect(central.close()).resolves.toBeUndefined()

    expectBlengThrow(() => central.beginAdapterObservation(), CENTRAL_CLOSED)
    expectBlengThrow(() => central.beginDeviceQuery('connected', []), CENTRAL_CLOSED)
    expectBlengThrow(() => central.adoptPeripheral('key'), CENTRAL_CLOSED)
    expectBlengThrow(() => central.beginAdoptPlatform('platform'), CENTRAL_CLOSED)
    expectBlengThrow(() => central.beginCompanionPresence(), CENTRAL_CLOSED)
  })

  it('translates generated submission errors into BlengOperationError', async () => {
    const thrown = { tag: 'Busy' }
    const fail = jest.fn(() => {
      throw thrown
    })
    mockControl.central = makeCentral(startedOwner(), {
      beginObserveAdapter: fail,
      beginQueryDevices: fail,
      adoptPeripheral: fail,
      beginAdoptPlatform: fail,
      beginObserveCompanionPresence: fail,
    })

    const central = await createStartedCentral()
    const busy = {
      domain: 'lifecycle',
      code: 'central.busy',
      message: 'Central operation is already in progress.',
    }

    expectBlengThrow(() => central.beginAdapterObservation(), busy)
    expectBlengThrow(() => central.beginDeviceQuery('connected', []), busy)
    expectBlengThrow(() => central.adoptPeripheral('key'), busy)
    expectBlengThrow(() => central.beginAdoptPlatform('platform'), busy)
    expectBlengThrow(() => central.beginCompanionPresence(), busy)
  })
})

describe('SinglePullCursor detach-before-busy and shareLane terminal close', () => {
  it('returns detached instead of pull_busy when detach() races an in-flight adapter pull', async () => {
    let releasePull
    const adapterObservation = {
      nextObservation: jest.fn(
        () =>
          new Promise((resolve) => {
            releasePull = resolve
          }),
      ),
      detach: jest.fn(),
    }
    mockControl.central = makeCentral(startedOwner(), {
      beginObserveAdapter: jest.fn(() => adapterObservation),
    })

    const central = await createStartedCentral()
    const lane = central.beginAdapterObservation()
    const first = lane.nextEvent(5_000)
    lane.detach()

    await expect(lane.nextEvent(5_000)).resolves.toMatchObject({
      kind: 'ended',
      ended: { reason: 'detached' },
    })

    releasePull({ tag: 'Ended', inner: { reason: 2 } })
    await expect(first).resolves.toMatchObject({
      kind: 'ended',
      ended: { reason: 'detached' },
    })
  })

  it('stops delivering a terminal event to remaining shareLane listeners after close()', async () => {
    const { shareLane } = require('../src/share')
    let resolveNext
    const lane = {
      nextEvent: jest.fn(
        () =>
          new Promise((resolve) => {
            resolveNext = resolve
          }),
      ),
      detach: jest.fn(),
    }
    const shared = shareLane(lane)
    const seen = []
    shared.subscribe((event) => {
      seen.push(['first', event.kind])
      shared.close()
    })
    shared.subscribe((event) => {
      seen.push(['second', event.kind])
    })

    resolveNext({ kind: 'ended', ended: { reason: 'requested' } })
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(seen).toEqual([['first', 'ended']])
  })
})
