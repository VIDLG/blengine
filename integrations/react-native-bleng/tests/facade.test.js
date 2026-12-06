/* eslint-disable @typescript-eslint/no-var-requires */
/**
 * Pure-JS exercise of the ubrn central/scan facade.
 *
 * The generated modules are faked in full, so this file never loads the ubrn native image and
 * never requires a device. What is checked is the facade's own projection and lifecycle logic.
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
  AndroidScanMode: {
    LowPower: 0,
    Balanced: 1,
    LowLatency: 2,
    Opportunistic: 3,
  },
  AndroidScanPhy: {
    Le1m: 0,
    Le2m: 1,
    LeCoded: 2,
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
  ConnectionPriority: {
    Balanced: 0,
    High: 1,
    LowPower: 2,
  },
  DeviceQueryKind: {
    Connected: 0,
    Bonded: 1,
    Companion: 2,
  },
  BondState: {
    None: 0,
    Bonding: 1,
    Bonded: 2,
  },
  NotificationMode: {
    Notification: 0,
    Indication: 1,
  },
  NotificationModeRequest: {
    PlatformDefault: 0,
    RequireNotification: 1,
    RequireIndication: 2,
  },
  WriteType: {
    WithResponse: 0,
    WithoutResponse: 1,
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
    ForeignNotificationEndReason: {
      Disabled: 0,
      ConnectionClosed: 1,
      OwnerClosed: 2,
      Overflow: 3,
      GattInvalidated: 4,
    },
    ForeignAdapterObservation_Tags: {
      Snapshot: 'Snapshot',
      Ended: 'Ended',
    },
    ForeignCompanionPresenceObservation_Tags: {
      Presence: 'Presence',
      Ended: 'Ended',
    },
    ForeignBondProgress_Tags: {
      State: 'State',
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
const {
  createBlengCentral,
  getBlengCentral,
  closeBlengCentral,
} = require('@blengine/react-native-bleng')
const { BlengOperationError } = require('../src/pending')

const FAILURE = {
  domain: 1,
  code: 'bleng.dispatch_rejected.not_supported',
  message: 'The platform does not support this operation.',
}

function ffiError(failure) {
  return { tag: 'Operation', inner: { failure } }
}

function makeScan(overrides = {}) {
  const scan = {
    waitStarted: jest.fn(async () => undefined),
    cancelStart: jest.fn(async () => 0),
    nextObservations: jest.fn(async () => ({ advertisements: [] })),
    beginStop: jest.fn(() => ({
      wait: jest.fn(async () => undefined),
      cancel: jest.fn(async () => 0),
    })),
    detach: jest.fn(),
    isScanning: jest.fn(() => true),
    ...overrides,
  }
  return scan
}

function makeSupervisor(started, overrides = {}) {
  return {
    ownerId: jest.fn(() => 42n),
    start: jest.fn(async () => started),
    shutdownReceipt: jest.fn(async () => ({ ownerClosed: true })),
    beginScan: jest.fn(() => makeScan()),
    ...overrides,
  }
}

function startedOwner(state = 4) {
  return {
    adapterSnapshot: {
      state,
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
  jest.clearAllMocks()
})

describe('createCentral', () => {
  it('assembles a fresh owner, starts it, and exposes the adapter snapshot', async () => {
    const central = await createCentral()

    expect(mockControl.configs).toHaveLength(1)

    expect(mockControl.supervisor.start).toHaveBeenCalledTimes(1)
    expect(central.adapter).toEqual({
      state: 'poweredOn',
      scanAuthorization: 'authorized',
      connectionAuthorization: 'authorized',
      name: 'LabPhone',
    })
  })

  it('projects the resetting adapter state from the initial snapshot', async () => {
    mockControl.supervisor = makeSupervisor(startedOwner(1))
    const central = await createCentral()

    expect(central.adapter.state).toBe('resetting')
  })

  it('maps a startup refusal to the native central classification', async () => {
    mockControl.constructError = { tag: 'Busy' }

    await expect(createCentral()).rejects.toMatchObject({
      failure: {
        domain: 'lifecycle',
        code: 'central.busy',
        message: 'Central operation is already in progress.',
      },
    })
  })

  it('retains the supervisor through the bridge retirement hook with a decimal owner id', async () => {
    const hold = jest.fn(() => true)
    NativeModules.NativeBlengBridge = { hold, retire: jest.fn() }

    await createCentral()

    expect(hold).toHaveBeenCalledTimes(1)
    expect(hold).toHaveBeenCalledWith('42')
    expect(typeof hold.mock.calls[0][0]).toBe('string')
  })

  it('refuses to start an unretained central when NativeBlengBridge.hold returns false', async () => {
    const hold = jest.fn(() => false)
    const retire = jest.fn()
    NativeModules.NativeBlengBridge = {
      ...NativeModules.NativeBlengBridge,
      hold,
      retire,
    }

    await expect(createCentral()).rejects.toMatchObject({
      failure: {
        domain: 'lifecycle',
        code: 'bridgeFailure',
      },
    })
    expect(hold).toHaveBeenCalledWith('42')
    expect(mockControl.supervisor.start).not.toHaveBeenCalled()
    expect(mockControl.supervisor.shutdownReceipt).toHaveBeenCalledTimes(1)
    // Because hold() returned false, no token was recorded in JS and retire() must not be called.
    expect(retire).not.toHaveBeenCalled()
  })

  it('aligns toCentralFailure codes with Rust central_error_failure', () => {
    const { toCentralFailure } = require('../src/facade/errors')

    expect(toCentralFailure({ tag: 'Closed' })).toMatchObject({
      domain: 'lifecycle',
      code: 'central.closed',
    })
    expect(toCentralFailure({ tag: 'Timeout', inner: { detail: 'start timed out' } })).toEqual({
      domain: 'lifecycle',
      code: 'central.timeout',
      message: 'start timed out',
    })
    expect(toCentralFailure({ tag: 'Platform', inner: { detail: 'adapter fault' } })).toEqual({
      domain: 'lifecycle',
      code: 'central.platform_failure',
      message: 'adapter fault',
    })
  })

  it('cleans up the allocated owner when its handle cannot be retained', async () => {
    mockControl.supervisor.ownerId = jest.fn(() => 0n)
    await expect(createBlengCentral().initialize()).resolves.toHaveProperty('failure')
    expect(mockControl.supervisor.shutdownReceipt).toHaveBeenCalledTimes(1)
    expect(NativeModules.NativeBlengBridge.hold).not.toHaveBeenCalled()
  })
})

describe('scan submission', () => {
  it('rejects a refused submission with the typed failure info', async () => {
    mockControl.supervisor.beginScan = jest.fn(() => {
      throw ffiError(FAILURE)
    })
    const central = await createCentral()

    let caught
    try {
      central.beginScan({ serviceUuids: [], allowDuplicates: false })
    } catch (error) {
      caught = error
    }

    expect(caught).toBeInstanceOf(BlengOperationError)
    expect(caught.failure).toEqual({
      domain: 'submission',
      code: 'bleng.dispatch_rejected.not_supported',
      message: 'The platform does not support this operation.',
      platform: undefined,
    })
  })

  it('forwards scan options to the generated DTO without aliasing caller bytes', async () => {
    const central = await createCentral()
    const data = new Uint8Array([1, 2, 3]).buffer
    const mask = new Uint8Array([0xff, 0x00, 0xff]).buffer

    central.beginScan({
      serviceUuids: ['fff00000'],
      companyId: 89,
      minRssi: -60,
      manufacturerData: { companyId: 89, data, mask },
      android: { scanMode: 'lowLatency', phy: 'le2m', reportDelayMs: 0, legacy: true },
      allowDuplicates: true,
    })

    const options = mockControl.supervisor.beginScan.mock.calls[0][0]
    expect(options.serviceUuids).toEqual([{ value: 'fff00000' }])
    expect(options.companyId).toBe(89)
    expect(options.allowDuplicates).toBe(true)
    expect(options.android).toEqual({
      scanMode: 2,
      phy: 1,
      reportDelayMs: 0,
      legacy: true,
    })
    expect(options.manufacturerData.data).not.toBe(data)
    expect(new Uint8Array(options.manufacturerData.data)).toEqual(new Uint8Array([1, 2, 3]))
    expect(options.manufacturerData.mask).not.toBe(mask)
  })
})

describe('scan observations', () => {
  it('projects an advertisement with owned ArrayBuffer payloads and an owner-bound peripheral', async () => {
    const started = startedOwner()
    const sourceManufacturer = new Uint8Array([0x48, 0x75, 0x62]).buffer
    const sourceService = new Uint8Array([9, 8, 7])
    const generatedPeripheral = {
      key: () => 'peer-key',
      localName: () => 'Fixture',
      beginConnect: jest.fn(() => ({
        wait: async () => ({}),
        cancel: async () => 0,
      })),
    }
    const scan = makeScan({
      nextObservations: jest.fn(async () => ({
        advertisements: [
          {
            peripheral: generatedPeripheral,
            localName: 'Fixture',
            advertisedServices: [{ value: 'fff00000-0000-1000-8000-00805f9b34fb' }],
            manufacturerData: [{ companyId: 89, payload: sourceManufacturer }],
            serviceData: [
              {
                serviceUuid: { value: 'fff30000-0000-1000-8000-00805f9b34fb' },
                payload: sourceService,
              },
            ],
            rssi: -47,
            connectable: true,
          },
        ],
      })),
    })
    mockControl.supervisor = makeSupervisor(started, {
      beginScan: jest.fn(() => scan),
    })

    const central = await createCentral()
    const result = central.beginScan({ serviceUuids: [], allowDuplicates: false })
    const observation = await result.nextEvent(1_000)

    expect(scan.nextObservations).toHaveBeenCalledWith(64, 1_000)
    expect(observation.advertisement).toBeDefined()
    const advertisement = observation.advertisement
    expect(advertisement.localName).toBe('Fixture')
    expect(advertisement.rssi).toBe(-47)
    expect(advertisement.connectable).toBe(true)
    expect(advertisement.advertisedServices).toEqual(['fff00000-0000-1000-8000-00805f9b34fb'])

    const manufacturer = advertisement.manufacturerData[0]
    expect(manufacturer.companyId).toBe(89)
    expect(manufacturer.payload).toBeInstanceOf(ArrayBuffer)
    expect(manufacturer.payload).not.toBe(sourceManufacturer)
    expect(new Uint8Array(manufacturer.payload)).toEqual(new Uint8Array([0x48, 0x75, 0x62]))

    const service = advertisement.serviceData[0]
    expect(service.serviceUuid).toBe('fff30000-0000-1000-8000-00805f9b34fb')
    expect(service.payload).toBeInstanceOf(ArrayBuffer)
    expect(new Uint8Array(service.payload)).toEqual(new Uint8Array([9, 8, 7]))

    // The projection owns its bytes: mutating either native source must not change the result.
    new Uint8Array(sourceManufacturer)[0] = 0xff
    sourceService[0] = 0xff
    expect(new Uint8Array(manufacturer.payload)).toEqual(new Uint8Array([0x48, 0x75, 0x62]))
    expect(new Uint8Array(service.payload)).toEqual(new Uint8Array([9, 8, 7]))

    expect(advertisement.peripheral.key()).toBe('peer-key')
    expect(advertisement.peripheral.beginConnect()).toMatchObject({ connect: expect.anything() })
    expect(generatedPeripheral.beginConnect).toHaveBeenLastCalledWith(false)
    expect(advertisement.peripheral.beginAutoConnect()).toMatchObject({
      connect: expect.anything(),
    })
    expect(generatedPeripheral.beginConnect).toHaveBeenLastCalledWith(true)
  })

  it('drains a scan batch in one native crossing and detaches cleanly', async () => {
    const peripheral = (key) => ({
      key: () => key,
      localName: () => key,
      beginConnect: jest.fn(() => ({ wait: async () => ({}), cancel: async () => 0 })),
    })
    const scan = makeScan({
      nextObservations: jest.fn(async () => ({
        advertisements: [
          {
            peripheral: peripheral('p1'),
            localName: 'One',
            advertisedServices: [],
            manufacturerData: [],
            serviceData: [],
          },
          {
            peripheral: peripheral('p2'),
            localName: 'Two',
            advertisedServices: [],
            manufacturerData: [],
            serviceData: [],
          },
        ],
        ended: { reason: 0 },
      })),
    })
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      beginScan: jest.fn(() => scan),
    })

    const central = await createCentral()
    const lane = central.beginScan({ serviceUuids: [], allowDuplicates: false })

    const first = await lane.nextEvent(1_000)
    expect(first.advertisement.localName).toBe('One')
    const second = await lane.nextEvent(1_000)
    expect(second.advertisement.localName).toBe('Two')
    await expect(lane.nextEvent(1_000)).resolves.toEqual({
      ended: { reason: 'requested', failure: undefined },
    })
    expect(scan.nextObservations).toHaveBeenCalledTimes(1)

    lane.detach()
    expect(scan.detach).toHaveBeenCalledTimes(1)
    await expect(lane.nextEvent(1_000)).resolves.toEqual({
      failure: {
        domain: 'delivery',
        code: 'delivery.detached',
        message: 'scan observation was detached',
      },
    })
  })

  it('reports the ended arm with the shared end vocabulary', async () => {
    const scan = makeScan({
      nextObservations: jest.fn(async () => ({
        advertisements: [],
        ended: { reason: 2, failure: FAILURE },
      })),
    })
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      beginScan: jest.fn(() => scan),
    })

    const central = await createCentral()
    const observation = await central
      .beginScan({ serviceUuids: [], allowDuplicates: false })
      .nextEvent(1_000)

    expect(observation).toEqual({
      ended: {
        reason: 'failed',
        failure: {
          domain: 'submission',
          code: 'bleng.dispatch_rejected.not_supported',
          message: 'The platform does not support this operation.',
          platform: undefined,
        },
      },
    })
  })

  it('reports the failure arm as data', async () => {
    const scan = makeScan({
      nextObservations: jest.fn(async () => {
        throw ffiError(FAILURE)
      }),
    })
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      beginScan: jest.fn(() => scan),
    })

    const central = await createCentral()
    const observation = await central
      .beginScan({ serviceUuids: [], allowDuplicates: false })
      .nextEvent(1_000)

    expect(observation).toEqual({
      failure: {
        domain: 'submission',
        code: 'bleng.dispatch_rejected.not_supported',
        message: 'The platform does not support this operation.',
        platform: undefined,
      },
    })
  })

  it('fails closed when a scan batch carries neither advertisements nor an end', async () => {
    const scan = makeScan({
      nextObservations: jest.fn(async () => ({ advertisements: [] })),
    })
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      beginScan: jest.fn(() => scan),
    })

    const central = await createCentral()
    const observation = await central
      .beginScan({ serviceUuids: [], allowDuplicates: false })
      .nextEvent(1_000)

    expect(observation).toEqual({
      failure: {
        domain: 'delivery',
        code: 'bridgeFailure',
        message: 'Native scan bridge failed.',
      },
    })
  })

  it('validates timeoutMs before popping buffered scan items and fails closed on owner retirement', async () => {
    const peripheral = (key) => ({
      key: () => key,
      localName: () => key,
      beginConnect: jest.fn(() => ({ wait: async () => ({}), cancel: async () => 0 })),
    })
    const scan = makeScan({
      nextObservations: jest.fn(async () => ({
        advertisements: [
          {
            peripheral: peripheral('p1'),
            localName: 'One',
            advertisedServices: [],
            manufacturerData: [],
            serviceData: [],
          },
          {
            peripheral: peripheral('p2'),
            localName: 'Two',
            advertisedServices: [],
            manufacturerData: [],
            serviceData: [],
          },
          {
            peripheral: peripheral('p3'),
            localName: 'Three',
            advertisedServices: [],
            manufacturerData: [],
            serviceData: [],
          },
        ],
      })),
    })
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      beginScan: jest.fn(() => scan),
    })

    const central = await createCentral()
    const lane = central.beginScan({ serviceUuids: [], allowDuplicates: false })

    // Pull first item so Two and Three sit in the JS batch buffer.
    expect((await lane.nextEvent(1_000)).advertisement.localName).toBe('One')

    // Invalid timeout must fail synchronously/cleanly BEFORE popping buffered item Two.
    for (const badTimeout of [0, -1, 1.5, Number.NaN, 86_400_001]) {
      await expect(lane.nextEvent(badTimeout)).resolves.toMatchObject({
        failure: { domain: 'input', code: 'invalid_timeout' },
      })
    }
    // Item Two must still be intact.
    expect((await lane.nextEvent(1_000)).advertisement.localName).toBe('Two')

    // Closing the owner must clear buffered item Three and return ownerClosed immediately.
    await central.close()
    await expect(lane.nextEvent(1_000)).resolves.toEqual({
      ended: { reason: 'ownerClosed', failure: undefined },
    })
    expect(scan.nextObservations).toHaveBeenCalledTimes(1)
  })
})

describe('public central lifecycle', () => {
  it('shares assembly and drains a late start before answering concurrent close calls', async () => {
    const central = createBlengCentral()
    const started = startedOwner()
    let finishStart
    mockControl.supervisor.start.mockImplementation(
      () => new Promise((resolve) => { finishStart = resolve }),
    )
    const first = central.initialize()
    const second = central.initialize()
    const closing = central.close()
    expect(central.close()).toBe(closing)
    expect(central.beginAdapterObservation().failure.code).toBe('owner_closed')
    expect(mockControl.supervisor.start).toHaveBeenCalledTimes(1)
    expect(mockControl.supervisor.shutdownReceipt).not.toHaveBeenCalled()
    finishStart(started)
    for (const pending of [first, second, central.initialize()]) {
      await expect(pending).resolves.toMatchObject({ failure: { code: 'owner_closed' } })
    }
    await expect(closing).resolves.toEqual({ closed: true })
    expect(mockControl.supervisor.shutdownReceipt).toHaveBeenCalledTimes(1)
    expect(NativeModules.NativeBlengBridge.retire).toHaveBeenCalledTimes(1)
  })

  it('returns the cleanup receipt when a pending start fails during close', async () => {
    const central = createBlengCentral()
    const failure = { domain: 5, code: 'retirement_cleanup', message: 'retirement cleanup failed' }
    mockControl.supervisor.start.mockRejectedValueOnce({ tag: 'Busy' })
    mockControl.supervisor.shutdownReceipt.mockResolvedValueOnce({ ownerClosed: true, failure })
    const initializing = central.initialize()
    const closing = central.close()
    await expect(initializing).resolves.toMatchObject({ failure: { code: 'central.busy' } })
    await expect(closing).resolves.toEqual({
      closed: true,
      failure: {
        domain: 'lifecycle',
        code: 'retirement_cleanup',
        message: 'retirement cleanup failed',
        platform: undefined,
      },
    })
    expect(central.close()).toBe(closing)
    expect(mockControl.supervisor.shutdownReceipt).toHaveBeenCalledTimes(1)
  })

  it('keeps a refused owner for retry and preserves terminal cleanup evidence', async () => {
    const central = getBlengCentral()
    await expect(central.initialize()).resolves.toHaveProperty('snapshot')
    const failure = {
      domain: 5,
      code: 'central_busy',
      message: 'central operation is already in progress',
    }
    const cleanup = {
      domain: 5,
      code: 'retirement_cleanup',
      message: 'retirement cleanup failed',
    }
    mockControl.supervisor.shutdownReceipt
      .mockResolvedValueOnce({ ownerClosed: false, failure })
      .mockResolvedValueOnce({ ownerClosed: true, failure: cleanup })
    await expect(closeBlengCentral()).resolves.toEqual({
      closed: false,
      failure: {
        domain: 'lifecycle',
        code: 'central_busy',
        message: 'central operation is already in progress',
        platform: undefined,
      },
    })
    expect(getBlengCentral()).toBe(central)
    expect(NativeModules.NativeBlengBridge.retire).not.toHaveBeenCalled()
    await expect(central.initialize()).resolves.toMatchObject({ failure: { code: 'owner_closed' } })
    const terminal = {
      closed: true,
      failure: {
        domain: 'lifecycle',
        code: 'retirement_cleanup',
        message: 'retirement cleanup failed',
        platform: undefined,
      },
    }
    await expect(closeBlengCentral()).resolves.toEqual(terminal)
    await expect(central.close()).resolves.toEqual(terminal)
    expect(mockControl.supervisor.shutdownReceipt).toHaveBeenCalledTimes(2)
    expect(NativeModules.NativeBlengBridge.retire).toHaveBeenCalledTimes(1)
    expect(getBlengCentral()).not.toBe(central)
    await closeBlengCentral()
  })

  it('retries failed validation, caches success across owners, and retires each owner hold independently', async () => {
    const validate = require('../src/generated/bleng_ffi').default.initialize
    validate.mockImplementationOnce(() => {
      throw new Error('checksum mismatch')
    })
    const older = createBlengCentral()
    await expect(older.initialize()).resolves.toMatchObject({
      failure: { message: 'checksum mismatch' },
    })
    expect(mockControl.configs).toHaveLength(0)
    await expect(older.initialize()).resolves.toHaveProperty('snapshot')
    const newer = createBlengCentral()
    mockControl.supervisor = makeSupervisor(startedOwner(), {
      ownerId: jest.fn(() => 18446744073709551615n),
    })
    await expect(newer.initialize()).resolves.toHaveProperty('snapshot')
    expect(validate).toHaveBeenCalledTimes(2)
    expect(NativeModules.NativeBlengBridge.install).toHaveBeenCalledTimes(2)
    expect(NativeModules.NativeBlengBridge.hold.mock.calls).toEqual([
      ['42'],
      ['18446744073709551615'],
    ])
    await older.close()
    expect(NativeModules.NativeBlengBridge.retire.mock.calls).toEqual([['42']])
    await newer.close()
    expect(NativeModules.NativeBlengBridge.retire.mock.calls).toEqual([
      ['42'],
      ['18446744073709551615'],
    ])
  })
})

describe('close', () => {
  it('shares one in-flight shutdown and refuses submissions while closing', async () => {
    let resolveShutdown
    const shutdownGate = new Promise((resolve) => {
      resolveShutdown = resolve
    })
    const shutdown = jest.fn(() => shutdownGate)
    mockControl.supervisor = makeSupervisor(startedOwner(), { shutdownReceipt: shutdown })

    const central = await createCentral()
    const first = central.close()
    const second = central.close()

    expect(second).toBe(first)
    expect(shutdown).toHaveBeenCalledTimes(1)
    expect(() => central.beginScan({ serviceUuids: [], allowDuplicates: false })).toThrow(
      /No started session is available/,
    )

    resolveShutdown({ ownerClosed: true })
    await expect(first).resolves.toEqual({ closed: true })

    expect(() => central.beginScan({ serviceUuids: [], allowDuplicates: false })).toThrow(
      /No started session is available/,
    )
    await expect(central.close()).resolves.toEqual({ closed: true })
    expect(shutdown).toHaveBeenCalledTimes(1)
  })

  it('clears the in-flight guard when shutdown is refused, so close can be retried', async () => {
    const shutdown = jest.fn(async () => {
      throw { tag: 'Busy' }
    })
    mockControl.supervisor = makeSupervisor(startedOwner(), { shutdownReceipt: shutdown })

    const central = await createCentral()
    const refused = await central.close()

    expect(refused).toEqual({
      closed: false,
      failure: {
        domain: 'lifecycle',
        code: 'central.busy',
        message: 'Central operation is already in progress.',
      },
    })

    // A close request keeps admission closed even when the shutdown itself is retryable.
    expect(() => central.beginScan({ serviceUuids: [], allowDuplicates: false })).toThrow(
      /No started session is available/,
    )

    shutdown.mockResolvedValue({ ownerClosed: true })
    await expect(central.close()).resolves.toEqual({ closed: true })
    expect(shutdown).toHaveBeenCalledTimes(2)
  })
})
