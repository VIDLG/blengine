/* eslint-disable @typescript-eslint/no-var-requires */
/**
 * Pure-JS coverage of the ubrn facade's adapter, inventory and companion lanes.
 *
 * The generated modules are faked in full, so this file never loads the ubrn native image and
 * never requires a device. What is checked is the facade's projection, its union-arm answers and
 * its lifecycle behaviour.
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
      return mockControl.supervisor
    }

    // The facade picks the platform constructor; both assemble the same owner shape.
    static nativeApple() {
      return Central.nativeAndroid()
    }
  }

  return {
    __esModule: true,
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
  supervisor: undefined,
}

const { NativeModules } = require('react-native')
const { createCentral } = require('../src/facade/central')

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
  code: 'bridgeFailure',
  message: 'Native adapter bridge failed.',
}

const UNAVAILABLE = {
  failure: {
    domain: 'lifecycle',
    code: 'submissionUnavailable',
    message: 'No started session is available.',
  },
}

function ffiError(failure) {
  return { tag: 'Operation', inner: { failure } }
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

function makeSupervisor(started, overrides = {}) {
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
  mockControl.supervisor = makeSupervisor(startedOwner())
  NativeModules.NativeBlengBridge = { hold: jest.fn(() => true), retire: jest.fn() }
})

describe('initialize', () => {
  it('answers with the snapshot the owner was started with', async () => {
    const central = await createCentral()

    await expect(central.initialize()).resolves.toEqual({
      snapshot: {
        state: 'poweredOn',
        scanAuthorization: 'authorized',
        connectionAuthorization: 'authorized',
        name: 'LabPhone',
      },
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
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      beginObserveAdapter: jest.fn(() => observation),
    })

    const central = await createCentral()
    const submission = central.beginAdapterObservation()

    expect(submission.failure).toBeUndefined()
    await expect(submission.adapterObservation.nextEvent(1_000)).resolves.toEqual({
      snapshot: {
        state: 'poweredOff',
        scanAuthorization: 'denied',
        connectionAuthorization: 'restricted',
        name: 'LabPhone',
      },
    })
    await expect(submission.adapterObservation.nextEvent(1_000)).resolves.toEqual({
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
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      beginObserveAdapter: jest.fn(() => observation),
    })

    const central = await createCentral()
    const lane = central.beginAdapterObservation().adapterObservation

    await expect(lane.nextEvent(1_000)).resolves.toEqual({ ended: { reason: 'ownerClosed' } })
    await expect(lane.nextEvent(1_000)).resolves.toEqual({ ended: { reason: 'detached' } })
  })

  it('projects the failure arm and fails closed on an unknown observation tag', async () => {
    const observation = {
      nextObservation: jest
        .fn()
        .mockRejectedValueOnce(ffiError(FAILURE))
        .mockResolvedValueOnce({ tag: 'Unexpected' }),
      detach: jest.fn(),
    }
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      beginObserveAdapter: jest.fn(() => observation),
    })

    const central = await createCentral()
    const lane = central.beginAdapterObservation().adapterObservation

    await expect(lane.nextEvent(1_000)).resolves.toEqual({ failure: PROJECTED_FAILURE })
    await expect(lane.nextEvent(1_000)).resolves.toEqual({ failure: BRIDGE_FAILURE })
  })

  it('returns the failure arm for a refused submission instead of throwing', async () => {
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      beginObserveAdapter: jest.fn(() => {
        throw ffiError(FAILURE)
      }),
    })

    const central = await createCentral()

    expect(() => central.beginAdapterObservation()).not.toThrow()
    expect(central.beginAdapterObservation()).toEqual({ failure: PROJECTED_FAILURE })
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
    const supervisor = makeSupervisor(startedOwner(), {
      beginQueryDevices: jest.fn(() => query),
    })
    mockControl.supervisor = supervisor

    const central = await createCentral()

    for (const kind of ['connected', 'bonded', 'companion']) {
      const submission = central.beginDeviceQuery(kind, ['fff00000'])
      expect(submission.failure).toBeUndefined()
      await expect(submission.query.wait(1_000)).resolves.toEqual({
        devices: [
          {
            key: 'key-connected',
            platformId: 'AA:BB:CC:DD:EE:FF',
            localName: 'Fixture',
            connected: true,
            bonded: false,
          },
        ],
      })
      await expect(submission.query.cancel()).resolves.toEqual({ outcome: 'requested' })
    }

    const calls = supervisor.beginQueryDevices.mock.calls
    expect(calls.map((call) => call[0])).toEqual([0, 1, 2])
    expect(calls.map((call) => call[1])).toEqual([
      [{ value: 'fff00000' }],
      [{ value: 'fff00000' }],
      [{ value: 'fff00000' }],
    ])
    // The caller's array is copied so a later mutation cannot change the submitted request.
    expect(calls[0][1]).not.toBe(calls[1][1])
  })

  it('returns the failure arm for a refused query', async () => {
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      beginQueryDevices: jest.fn(() => {
        throw ffiError(FAILURE)
      }),
    })

    const central = await createCentral()

    expect(central.beginDeviceQuery('companion', [])).toEqual({ failure: PROJECTED_FAILURE })
  })

  it('projects a wait failure as data', async () => {
    const query = {
      wait: jest.fn(async () => {
        throw ffiError(FAILURE)
      }),
      cancel: jest.fn(async () => CANCEL_REQUESTED),
    }
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      beginQueryDevices: jest.fn(() => query),
    })

    const central = await createCentral()
    const lane = central.beginDeviceQuery('bonded', []).query

    await expect(lane.wait(1_000)).resolves.toEqual({ failure: PROJECTED_FAILURE })
  })
})

describe('adoption', () => {
  it('adopts an inventory key as an owner-bound peripheral capability', async () => {
    const started = startedOwner()
    const peripheral = makePeripheral()
    const supervisor = makeSupervisor(started, {
      adoptPeripheral: jest.fn(() => peripheral),
    })
    mockControl.supervisor = supervisor

    const central = await createCentral()
    const submission = central.adoptPeripheral('peer-key')

    expect(submission.failure).toBeUndefined()
    expect(submission.peripheral.key()).toBe('peer-key')
    expect(submission.peripheral.localName()).toBe('Fixture')
    expect(supervisor.adoptPeripheral.mock.calls[0][0]).toBe('peer-key')
  })

  it('returns the failure arm for an unknown inventory key', async () => {
    const supervisor = makeSupervisor(startedOwner(), {
      adoptPeripheral: jest.fn(() => {
        throw ffiError(NOT_FOUND)
      }),
    })
    mockControl.supervisor = supervisor

    const central = await createCentral()

    expect(central.adoptPeripheral('missing')).toEqual({ failure: PROJECTED_NOT_FOUND })
  })

  it('resolves a platform identity through wait and wraps the peripheral', async () => {
    const started = startedOwner()
    const peripheral = makePeripheral()
    const adoption = {
      wait: jest.fn(async () => peripheral),
      cancel: jest.fn(async () => CANCEL_REQUESTED),
    }
    const supervisor = makeSupervisor(started, {
      beginAdoptPlatform: jest.fn(() => adoption),
    })
    mockControl.supervisor = supervisor

    const central = await createCentral()
    const submission = central.adoptPlatform('AA:BB:CC:DD:EE:FF')

    expect(submission.failure).toBeUndefined()
    const result = await submission.adoption.wait(1_000)
    expect(result.failure).toBeUndefined()
    expect(result.peripheral.key()).toBe('peer-key')

    await expect(submission.adoption.cancel()).resolves.toEqual({ outcome: 'requested' })
    expect(supervisor.beginAdoptPlatform.mock.calls[0][0]).toBe('AA:BB:CC:DD:EE:FF')
  })

  it('projects an unresolved platform identity as not_found', async () => {
    const adoption = {
      wait: jest.fn(async () => {
        throw ffiError(NOT_FOUND)
      }),
      cancel: jest.fn(async () => CANCEL_REQUESTED),
    }
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      beginAdoptPlatform: jest.fn(() => adoption),
    })

    const central = await createCentral()
    const lane = central.adoptPlatform('missing').adoption

    await expect(lane.wait(1_000)).resolves.toEqual({ failure: PROJECTED_NOT_FOUND })
  })

  it('returns the failure arm for a refused platform-adopt submission', async () => {
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      beginAdoptPlatform: jest.fn(() => {
        throw ffiError(FAILURE)
      }),
    })

    const central = await createCentral()

    expect(central.adoptPlatform('AA:BB')).toEqual({ failure: PROJECTED_FAILURE })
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
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      beginObserveCompanionPresence: jest.fn(() => presenceObservation),
    })

    const central = await createCentral()
    const submission = central.beginCompanionPresence()

    expect(submission.failure).toBeUndefined()
    const lane = submission.companionPresence

    await expect(lane.nextEvent(1_000)).resolves.toEqual({
      present: true,
      key: 'key-1',
      localName: 'Fixture',
    })
    await expect(lane.nextEvent(1_000)).resolves.toEqual({ present: false, key: 'key-1' })
    await expect(lane.nextEvent(1_000)).resolves.toEqual({ ended: { reason: 'ownerClosed' } })
    await expect(lane.nextEvent(1_000)).resolves.toEqual({ ended: { reason: 'detached' } })
    await expect(lane.nextEvent(1_000)).resolves.toEqual({ failure: PROJECTED_FAILURE })
    await expect(lane.nextEvent(1_000)).resolves.toEqual({ failure: BRIDGE_FAILURE })
  })

  it('returns the failure arm for a refused submission', async () => {
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      beginObserveCompanionPresence: jest.fn(() => {
        throw ffiError(FAILURE)
      }),
    })

    const central = await createCentral()

    expect(central.beginCompanionPresence()).toEqual({ failure: PROJECTED_FAILURE })
  })
})

describe('submission union arms', () => {
  it('returns the failure arm for every lane after close instead of throwing', async () => {
    const central = await createCentral()
    await expect(central.close()).resolves.toEqual({ closed: true })

    expect(central.beginAdapterObservation()).toEqual(UNAVAILABLE)
    expect(central.beginDeviceQuery('connected', [])).toEqual(UNAVAILABLE)
    expect(central.adoptPeripheral('key')).toEqual(UNAVAILABLE)
    expect(central.adoptPlatform('platform')).toEqual(UNAVAILABLE)
    expect(central.beginCompanionPresence()).toEqual(UNAVAILABLE)
  })

  it('never throws when the generated submission itself throws', async () => {
    const thrown = { tag: 'Busy' }
    const fail = jest.fn(() => {
      throw thrown
    })
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      beginObserveAdapter: fail,
      beginQueryDevices: fail,
      adoptPeripheral: fail,
      beginAdoptPlatform: fail,
      beginObserveCompanionPresence: fail,
    })

    const central = await createCentral()
    const busy = {
      failure: {
        domain: 'lifecycle',
        code: 'central.busy',
        message: 'Central operation is already in progress.',
      },
    }

    expect(central.beginAdapterObservation()).toEqual(busy)
    expect(central.beginDeviceQuery('connected', [])).toEqual(busy)
    expect(central.adoptPeripheral('key')).toEqual(busy)
    expect(central.adoptPlatform('platform')).toEqual(busy)
    expect(central.beginCompanionPresence()).toEqual(busy)
  })
})
