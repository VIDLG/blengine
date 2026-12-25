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
  central: undefined,
}

const { NativeModules } = require('react-native')
const {
  createBlengCentral,
  getBlengCentral,
  closeBlengCentral,
} = require('@blengine/react-native-bleng')
const { BlengOperationError } = require('../src/operation')

async function createStartedCentral() {
  const central = createBlengCentral()
  const adapter = await central.initialize()
  return { central, adapter }
}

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

function makeCentral(started, overrides = {}) {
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
  jest.clearAllMocks()
})

describe('createBlengCentral & initialize', () => {
  it('assembles a fresh owner, starts it, and exposes the adapter snapshot', async () => {
    const { adapter } = await createStartedCentral()

    expect(mockControl.configs).toHaveLength(1)

    expect(mockControl.central.start).toHaveBeenCalledTimes(1)
    expect(adapter).toEqual({
      state: 'poweredOn',
      scanAuthorization: 'authorized',
      connectionAuthorization: 'authorized',
      name: 'LabPhone',
    })
  })

  it('projects the resetting adapter state from the initial snapshot', async () => {
    mockControl.central = makeCentral(startedOwner(1))
    const { adapter } = await createStartedCentral()

    expect(adapter.state).toBe('resetting')
  })

  it('maps a startup refusal to the native central classification', async () => {
    mockControl.constructError = { tag: 'Busy' }

    await expect(createBlengCentral().initialize()).rejects.toMatchObject({
      failure: {
        domain: 'lifecycle',
        code: 'central.busy',
        message: 'Central operation is already in progress.',
      },
    })
  })

  it('retains the central through the bridge retirement hook with a decimal owner id', async () => {
    const hold = jest.fn(() => true)
    NativeModules.NativeBlengBridge = {
      ...NativeModules.NativeBlengBridge,
      hold,
      retire: jest.fn(),
    }

    await createStartedCentral()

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

    await expect(createBlengCentral().initialize()).rejects.toMatchObject({
      failure: {
        domain: 'lifecycle',
        code: 'bridge_failure',
      },
    })
    expect(hold).toHaveBeenCalledWith('42')
    expect(mockControl.central.start).not.toHaveBeenCalled()
    expect(mockControl.central.shutdownReceipt).toHaveBeenCalledTimes(1)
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
    mockControl.central.ownerId = jest.fn(() => 0n)
    await expect(createBlengCentral().initialize()).rejects.toBeInstanceOf(BlengOperationError)
    expect(mockControl.central.shutdownReceipt).toHaveBeenCalledTimes(1)
    expect(NativeModules.NativeBlengBridge.hold).not.toHaveBeenCalled()
  })
})

describe('scan submission', () => {
  it('rejects a refused submission with the typed failure info', async () => {
    mockControl.central.beginScan = jest.fn(() => {
      throw ffiError(FAILURE)
    })
    const { central } = await createStartedCentral()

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

  it.each([
    ['companyId', 0, 0xffff, (companyId) => ({ companyId })],
    ['manufacturerData.companyId', 0, 0xffff, (companyId) => ({
      manufacturerData: { companyId, data: new Uint8Array([1]) },
    })],
    ['minRssi', -32768, 32767, (minRssi) => ({ minRssi })],
    ['android.reportDelayMs', 0, 0xffffffff, (reportDelayMs) => ({ android: { reportDelayMs } })],
  ])('checks %s before fixed-width encoding', async (field, min, max, options) => {
    const { central } = await createStartedCentral()
    for (const value of [min - 1, max + 1, 0.5, NaN, Infinity, -Infinity, null]) {
      let caught
      try {
        central.beginScan(options(value))
      } catch (error) {
        caught = error
      }
      expect(caught).toBeInstanceOf(BlengOperationError)
      expect(caught.failure).toMatchObject({
        domain: 'input',
        code: 'invalid_scan_options',
        message: expect.stringContaining(field),
      })
    }
    expect(mockControl.central.beginScan).not.toHaveBeenCalled()

    for (const value of [min, max]) {
      central.beginScan(options(value))
      expect(mockControl.central.beginScan.mock.lastCall[0]).toHaveProperty(field, value)
    }
  })

  it('forwards scan options to the generated DTO without aliasing caller bytes', async () => {
    const { central } = await createStartedCentral()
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

    const options = mockControl.central.beginScan.mock.calls[0][0]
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

    // Cross-realm ArrayBuffer (e.g. Jest/Node vm) must preserve all bytes instead of truncating to 0.
    const vm = require('node:vm')
    const crossData = vm.runInNewContext('new Uint8Array([0xde, 0xad, 0xbe, 0xef]).buffer')
    const crossMask = vm.runInNewContext('new Uint8Array([0xff, 0x00, 0xff, 0xff]).buffer')
    central.beginScan({
      manufacturerData: { companyId: 89, data: crossData, mask: crossMask },
    })
    const crossOptions = mockControl.central.beginScan.mock.lastCall[0]
    expect(new Uint8Array(crossOptions.manufacturerData.data)).toEqual(
      new Uint8Array([0xde, 0xad, 0xbe, 0xef]),
    )
    expect(new Uint8Array(crossOptions.manufacturerData.mask)).toEqual(
      new Uint8Array([0xff, 0x00, 0xff, 0xff]),
    )
  })
})

describe('scan observations', () => {
  it('projects an advertisement with owned Uint8Array payloads and an owner-bound peripheral', async () => {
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
    mockControl.central = makeCentral(started, {
      beginScan: jest.fn(() => scan),
    })

    const { central } = await createStartedCentral()
    const result = central.beginScan({ serviceUuids: [], allowDuplicates: false })
    const observation = await result.nextEvent(1_000)

    expect(scan.nextObservations).toHaveBeenCalledWith(64, 1_000)
    expect(observation.kind).toBe('advertisement')
    const advertisement = observation.advertisement
    expect(advertisement.localName).toBe('Fixture')
    expect(advertisement.rssi).toBe(-47)
    expect(advertisement.connectable).toBe(true)
    expect(advertisement.advertisedServices).toEqual(['fff00000-0000-1000-8000-00805f9b34fb'])

    const manufacturer = advertisement.manufacturerData[0]
    expect(manufacturer.companyId).toBe(89)
    expect(manufacturer.payload).toBeInstanceOf(Uint8Array)
    expect(manufacturer.payload.buffer).not.toBe(sourceManufacturer)
    expect(manufacturer.payload).toEqual(new Uint8Array([0x48, 0x75, 0x62]))

    const service = advertisement.serviceData[0]
    expect(service.serviceUuid).toBe('fff30000-0000-1000-8000-00805f9b34fb')
    expect(service.payload).toBeInstanceOf(Uint8Array)
    expect(service.payload).toEqual(new Uint8Array([9, 8, 7]))

    // The projection owns its bytes: mutating either native source must not change the result.
    new Uint8Array(sourceManufacturer)[0] = 0xff
    sourceService[0] = 0xff
    expect(manufacturer.payload).toEqual(new Uint8Array([0x48, 0x75, 0x62]))
    expect(service.payload).toEqual(new Uint8Array([9, 8, 7]))

    expect(advertisement.peripheral.key).toBe('peer-key')
    expect(advertisement.peripheral.localName).toBe('Fixture')
    expect(typeof advertisement.peripheral.beginConnect().wait).toBe('function')
    expect(generatedPeripheral.beginConnect).toHaveBeenLastCalledWith(false)
    expect(typeof advertisement.peripheral.beginAutoConnect().wait).toBe('function')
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
    mockControl.central = makeCentral(startedOwner(), {
      beginScan: jest.fn(() => scan),
    })

    const { central } = await createStartedCentral()
    const lane = central.beginScan({ serviceUuids: [], allowDuplicates: false })

    const first = await lane.nextEvent(1_000)
    expect(first.kind).toBe('advertisement')
    expect(first.advertisement.localName).toBe('One')
    const second = await lane.nextEvent(1_000)
    expect(second.kind).toBe('advertisement')
    expect(second.advertisement.localName).toBe('Two')
    await expect(lane.nextEvent(1_000)).resolves.toEqual({
      kind: 'ended',
      ended: { reason: 'requested', failure: undefined },
    })
    expect(scan.nextObservations).toHaveBeenCalledTimes(1)

    lane.detach()
    expect(scan.detach).toHaveBeenCalledTimes(1)
    await expect(lane.nextEvent(1_000)).rejects.toMatchObject({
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
    mockControl.central = makeCentral(startedOwner(), {
      beginScan: jest.fn(() => scan),
    })

    const { central } = await createStartedCentral()
    const observation = await central
      .beginScan({ serviceUuids: [], allowDuplicates: false })
      .nextEvent(1_000)

    expect(observation).toEqual({
      kind: 'ended',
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

  it('rejects observation failures with BlengOperationError', async () => {
    const scan = makeScan({
      nextObservations: jest.fn(async () => {
        throw ffiError(FAILURE)
      }),
    })
    mockControl.central = makeCentral(startedOwner(), {
      beginScan: jest.fn(() => scan),
    })

    const { central } = await createStartedCentral()
    await expect(
      central.beginScan({ serviceUuids: [], allowDuplicates: false }).nextEvent(1_000),
    ).rejects.toMatchObject({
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
    mockControl.central = makeCentral(startedOwner(), {
      beginScan: jest.fn(() => scan),
    })

    const { central } = await createStartedCentral()
    await expect(
      central.beginScan({ serviceUuids: [], allowDuplicates: false }).nextEvent(1_000),
    ).rejects.toMatchObject({
      failure: {
        domain: 'delivery',
        code: 'bridge_failure',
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
    mockControl.central = makeCentral(startedOwner(), {
      beginScan: jest.fn(() => scan),
    })

    const { central } = await createStartedCentral()
    const lane = central.beginScan({ serviceUuids: [], allowDuplicates: false })

    // Pull first item so Two and Three sit in the JS batch buffer.
    expect((await lane.nextEvent(1_000)).advertisement.localName).toBe('One')

    // Invalid timeout must fail cleanly BEFORE popping buffered item Two.
    for (const badTimeout of [0, -1, 1.5, Number.NaN, 86_400_001]) {
      await expect(lane.nextEvent(badTimeout)).rejects.toMatchObject({
        failure: { domain: 'input', code: 'invalid_timeout' },
      })
    }
    // Item Two must still be intact.
    expect((await lane.nextEvent(1_000)).advertisement.localName).toBe('Two')

    // Closing the owner must clear buffered item Three and return ownerClosed immediately.
    await central.close()
    await expect(lane.nextEvent(1_000)).resolves.toEqual({
      kind: 'ended',
      ended: { reason: 'ownerClosed', failure: undefined },
    })
    expect(scan.nextObservations).toHaveBeenCalledTimes(1)
  })

  it('streams scan events via events() AsyncIterable, skipping bleng.timeout and detaching on early break', async () => {
    const peripheral = (key) => ({
      key: () => key,
      localName: () => key,
      samePeripheral: () => true,
      beginConnect: jest.fn(() => ({ wait: async () => ({}), cancel: async () => 0 })),
    })
    const timeoutErr = ffiError({
      domain: 3,
      code: 'bleng.timeout',
      message: 'idle timeout',
    })
    const scan = makeScan({
      nextObservations: jest
        .fn()
        .mockRejectedValueOnce(timeoutErr)
        .mockResolvedValueOnce({
          advertisements: [
            {
              peripheral: peripheral('p1'),
              localName: 'First',
              advertisedServices: [],
              manufacturerData: [],
              serviceData: [],
            },
            {
              peripheral: peripheral('p2'),
              localName: 'Second',
              advertisedServices: [],
              manufacturerData: [],
              serviceData: [],
            },
          ],
        }),
    })
    mockControl.central = makeCentral(startedOwner(), {
      beginScan: jest.fn(() => scan),
    })

    const { central } = await createStartedCentral()
    const lane = central.beginScan()
    const seen = []
    for await (const event of lane.events({ timeoutMs: 2_000 })) {
      seen.push(event)
      break
    }

    expect(seen).toHaveLength(1)
    expect(seen[0].kind).toBe('advertisement')
    expect(seen[0].advertisement.localName).toBe('First')
    expect(scan.nextObservations).toHaveBeenCalledWith(64, 2_000)
    expect(scan.detach).toHaveBeenCalledTimes(1)
  })
})

describe('shared facade contract: scan cursor', () => {
  const { scan } = require('../../../testkits/facade-contract.json')
  const { FailureDomain } = require('../src/generated/bleng_core')
  const { ForeignScanEndReason } = require('../src/generated/bleng_ffi')
  const ended = { advertisements: [], ended: { reason: ForeignScanEndReason.Requested } }
  const failure = (input) => ffiError({
    ...input,
    domain: input.domain === 'observation' ? FailureDomain.Observation : FailureDomain.Delivery,
  })
  let native, lane

  beforeEach(async () => {
    native = makeScan()
    mockControl.central.beginScan.mockReturnValue(native)
    const { central } = await createStartedCentral()
    lane = central.beginScan()
    await lane.waitUntilStarted()
  })

  it.each(scan.streams)('iterates $pulls', async ({ pulls, seen, breakEarly, detaches }) => {
    for (const step of pulls) {
      if (step === 'advertisement') {
        native.nextObservations.mockResolvedValueOnce({
          advertisements: [{ peripheral: {}, advertisedServices: [], manufacturerData: [], serviceData: [] }],
        })
      } else if (step === 'ended') {
        native.nextObservations.mockResolvedValueOnce(ended)
      } else {
        native.nextObservations.mockRejectedValueOnce(failure(scan[step]))
      }
    }
    const received = []
    for await (const event of lane.events({ timeoutMs: scan.pollMs })) {
      received.push(event.kind === 'ended' ? event.ended.reason : event.kind)
      if (breakEarly) break
    }
    expect(received).toEqual(seen)
    expect(native.detach).toHaveBeenCalledTimes(detaches)
    if (breakEarly) {
      await expect(lane.nextEvent()).rejects.toMatchObject({ failure: { code: scan.detached.code } })
    }
    expect(native.nextObservations.mock.calls).toEqual(pulls.map(() => [64, scan.pollMs]))
    expect(native.beginStop).not.toHaveBeenCalled()
    expect(native.cancelStart).not.toHaveBeenCalled()
  })

  it.each(['return', 'throw'])('%s closes a quiet pending scan without retrying', async (exit) => {
    const events = lane.events({ timeoutMs: 10 })
    await events[Symbol.asyncIterator]().return()
    const iterator = events[Symbol.asyncIterator]()
    expect(native.nextObservations).not.toHaveBeenCalled()
    expect(native.detach).not.toHaveBeenCalled()

    let expire
    native.nextObservations.mockReturnValueOnce(new Promise((_, reject) => { expire = reject }))
      .mockRejectedValueOnce(failure(scan.idle))
      .mockResolvedValueOnce(ended) // Bound a broken retry loop.
    const pending = iterator.next()
    const error = new Error('consumer stopped')
    const closing = exit === 'throw'
      ? expect(iterator.throw(error)).rejects.toBe(error)
      : expect(iterator.return()).resolves.toEqual({ done: true, value: undefined })
    expire(failure(scan.idle))
    await closing
    const results = await Promise.all([pending, iterator.return(), iterator.next()])
    expect(native.nextObservations.mock.calls).toEqual([[64, 10]])
    expect(results).toEqual(Array(3).fill({ done: true, value: undefined }))
    expect(native.detach).toHaveBeenCalledTimes(1)
    expect(native.beginStop).not.toHaveBeenCalled()
    expect(native.cancelStart).not.toHaveBeenCalled()
  })

  it('rejects overlap before native and preserves the entire original batch', async () => {
    let finish
    native.nextObservations.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
      .mockResolvedValueOnce(ended)
    const pending = lane.nextEvent(scan.pollMs)
    const other = lane.nextEvent(scan.pollMs)
    finish({ ...ended, advertisements: scan.batch.names.map((localName) => ({
      localName, peripheral: {}, advertisedServices: [], manufacturerData: [], serviceData: [],
    })) })
    await expect(other).rejects.toMatchObject({ failure: { code: scan.busy.code } })
    expect((await pending).advertisement.localName).toBe(scan.batch.names[0])
    await expect(lane.nextEvent(0)).rejects.toMatchObject({ code: 'invalid_timeout' })
    expect((await lane.nextEvent()).advertisement.localName).toBe(scan.batch.names[1])
    await expect(lane.nextEvent()).resolves.toMatchObject({ ended: { reason: scan.batch.end } })
    expect(native.nextObservations).toHaveBeenCalledTimes(1)
  })

  it('discards a late scan reply before decoding it, keeping stop independent', async () => {
    let finish
    native.nextObservations.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
    const pending = lane.nextEvent(scan.pollMs)
    lane.detach()
    finish({ advertisements: [] })
    await expect(pending).rejects.toMatchObject({ code: scan.detached.code })
    expect(native.beginStop).not.toHaveBeenCalled()
    await lane.beginStop().wait()
    expect(native.beginStop).toHaveBeenCalledTimes(1)
  })

  it('external return wakes a parked 30s scan pull immediately via detach', async () => {
    let rejectPull
    const native = {
      isScanning: () => true,
      waitStarted: jest.fn(async () => undefined),
      cancelStart: jest.fn(async () => 0),
      nextObservations: jest.fn(
        () => new Promise((_, reject) => { rejectPull = reject }),
      ),
      beginStop: jest.fn(),
      detach: jest.fn(() => {
        rejectPull(failure(scan.detached))
      }),
    }
    mockControl.central = makeCentral(startedOwner(), {
      beginScan: jest.fn(() => native),
    })
    const { central } = await createStartedCentral()
    const lane = central.beginScan()
    const iterator = lane.events({ timeoutMs: 30_000 })[Symbol.asyncIterator]()
    const pending = iterator.next()
    const startedAt = Date.now()
    const closing = iterator.return()
    await expect(pending).resolves.toEqual({ done: true, value: undefined })
    await expect(closing).resolves.toEqual({ done: true, value: undefined })
    expect(Date.now() - startedAt).toBeLessThan(200)
    expect(native.detach).toHaveBeenCalledTimes(1)
  })

  it('rejects untyped enum/null inputs with domain=input and formats ResourcesNotZero details', async () => {
    const { shareLane } = require('../src/share')
    const { toCentralFailure } = require('../src/facade/errors')
    const { central } = await createStartedCentral()
    expect(() => central.beginScan({ android: { scanMode: 'bogus' } })).toThrow(BlengOperationError)
    try {
      central.beginScan({ android: { scanMode: 'bogus' } })
    } catch (error) {
      expect(error.failure).toMatchObject({ domain: 'input', code: 'invalid_scan_options' })
    }
    expect(() => central.beginDeviceQuery('bogus')).toThrow(BlengOperationError)
    try {
      central.beginDeviceQuery('bogus')
    } catch (error) {
      expect(error.failure).toMatchObject({ domain: 'input', code: 'invalid_device_query_kind' })
    }
    expect(() => shareLane({ nextEvent: () => new Promise(() => {}) }, { timeoutMs: 0 })).toThrow(
      BlengOperationError,
    )
    const resources = toCentralFailure({
      tag: 'ResourcesNotZero',
      inner: { resources: [{ name: 'connections', count: 2 }] },
    })
    expect(resources).toMatchObject({
      domain: 'lifecycle',
      code: 'central.resources_not_zero',
      message: expect.stringContaining('connections=2'),
    })
  })

  it('clears retained terminal on shareLane close so late subscribers receive nothing', async () => {
    const { shareLane } = require('../src/share')
    const ended = { kind: 'ended', ended: { reason: 'requested' } }
    const shared = shareLane({ nextEvent: jest.fn(async () => ended), detach: jest.fn() })
    await Promise.resolve()
    await Promise.resolve()
    const beforeClose = jest.fn()
    shared.subscribe(beforeClose)
    expect(beforeClose).toHaveBeenCalledWith(ended)
    shared.close()
    const afterClose = jest.fn()
    shared.subscribe(afterClose)
    expect(afterClose).not.toHaveBeenCalled()
  })

  it('does not detach the pending pull when another iterator is refused', async () => {
    let finish
    native.nextObservations
      .mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
      .mockRejectedValueOnce(failure(scan.busy))
    const first = lane.nextEvent(scan.pollMs)
    const other = lane.events({ timeoutMs: scan.pollMs })[Symbol.asyncIterator]()
    const refused = other.next()
    const closing = other.return()
    await expect(refused).rejects.toBeInstanceOf(BlengOperationError)
    await expect(refused).rejects.toMatchObject({ code: scan.busy.code })
    await expect(closing).resolves.toMatchObject({ done: true })
    expect(native.nextObservations).toHaveBeenCalledTimes(1)
    finish({ advertisements: [{ peripheral: {}, advertisedServices: [], manufacturerData: [], serviceData: [] }] })
    await expect(first).resolves.toMatchObject({ kind: 'advertisement' })
    const retry = lane.events({ timeoutMs: scan.pollMs })[Symbol.asyncIterator]()
    await expect(retry.next()).rejects.toMatchObject({ failure: scan.busy })
    expect(native.detach).not.toHaveBeenCalled()
    expect(native.nextObservations).toHaveBeenCalledTimes(2)
  })
})

describe('public central lifecycle', () => {
  it('shares assembly and drains a late start before answering concurrent close calls', async () => {
    const central = createBlengCentral()
    const started = startedOwner()
    let finishStart
    mockControl.central.start.mockImplementation(
      () => new Promise((resolve) => { finishStart = resolve }),
    )
    const first = central.initialize()
    const second = central.initialize()
    const closing = central.close()
    expect(central.close()).toBe(closing)
    expect(() => central.beginAdapterObservation()).toThrow(BlengOperationError)
    try {
      central.beginAdapterObservation()
    } catch (error) {
      expect(error.code).toBe('central.closed')
    }
    expect(mockControl.central.start).toHaveBeenCalledTimes(1)
    expect(mockControl.central.shutdownReceipt).not.toHaveBeenCalled()
    finishStart(started)
    for (const pending of [first, second, central.initialize()]) {
      await expect(pending).rejects.toMatchObject({ code: 'central.closed' })
    }
    await expect(closing).resolves.toBeUndefined()
    expect(central.isClosed).toBe(true)
    expect(mockControl.central.shutdownReceipt).toHaveBeenCalledTimes(1)
    expect(NativeModules.NativeBlengBridge.retire).toHaveBeenCalledTimes(1)
  })

  it('rejects close() with the cleanup error when a pending start fails during close', async () => {
    const central = createBlengCentral()
    const failure = { domain: 5, code: 'retirement_cleanup', message: 'retirement cleanup failed' }
    mockControl.central.start.mockRejectedValueOnce({ tag: 'Busy' })
    mockControl.central.shutdownReceipt.mockResolvedValueOnce({ ownerClosed: true, failure })
    const initializing = central.initialize()
    const closing = central.close()
    await expect(initializing).rejects.toMatchObject({ code: 'central.busy' })
    await expect(closing).rejects.toMatchObject({
      failure: {
        domain: 'lifecycle',
        code: 'retirement_cleanup',
        message: 'retirement cleanup failed',
        platform: undefined,
      },
    })
    expect(central.isClosed).toBe(true)
    await expect(central.close()).rejects.toMatchObject({
      failure: {
        domain: 'lifecycle',
        code: 'retirement_cleanup',
        message: 'retirement cleanup failed',
        platform: undefined,
      },
    })
    expect(mockControl.central.shutdownReceipt).toHaveBeenCalledTimes(1)
  })

  it('keeps a refused owner for retry and clears the runtime slot once closed even with cleanup failure', async () => {
    const central = getBlengCentral()
    await expect(central.initialize()).resolves.toMatchObject({ state: 'poweredOn' })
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
    mockControl.central.shutdownReceipt
      .mockResolvedValueOnce({ ownerClosed: false, failure })
      .mockResolvedValueOnce({ ownerClosed: true, failure: cleanup })
    await expect(closeBlengCentral()).rejects.toMatchObject({
      failure: {
        domain: 'lifecycle',
        code: 'central_busy',
        message: 'central operation is already in progress',
        platform: undefined,
      },
    })
    expect(central.isClosed).toBe(false)
    expect(getBlengCentral()).toBe(central)
    expect(NativeModules.NativeBlengBridge.retire).not.toHaveBeenCalled()
    await expect(central.initialize()).rejects.toMatchObject({ code: 'central.closed' })
    await expect(closeBlengCentral()).rejects.toMatchObject({
      failure: {
        domain: 'lifecycle',
        code: 'retirement_cleanup',
        message: 'retirement cleanup failed',
        platform: undefined,
      },
    })
    expect(central.isClosed).toBe(true)
    await expect(central.close()).rejects.toMatchObject({
      failure: {
        domain: 'lifecycle',
        code: 'retirement_cleanup',
        message: 'retirement cleanup failed',
        platform: undefined,
      },
    })
    expect(mockControl.central.shutdownReceipt).toHaveBeenCalledTimes(2)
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
    await expect(older.initialize()).rejects.toMatchObject({
      failure: { message: 'checksum mismatch' },
    })
    expect(mockControl.configs).toHaveLength(0)
    await expect(older.initialize()).resolves.toMatchObject({ state: 'poweredOn' })
    const newer = createBlengCentral()
    mockControl.central = makeCentral(startedOwner(), {
      ownerId: jest.fn(() => 18446744073709551615n),
    })
    await expect(newer.initialize()).resolves.toMatchObject({ state: 'poweredOn' })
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
    mockControl.central = makeCentral(startedOwner(), { shutdownReceipt: shutdown })

    const { central } = await createStartedCentral()
    const first = central.close()
    const second = central.close()

    expect(second).toBe(first)
    expect(shutdown).toHaveBeenCalledTimes(1)
    expect(() => central.beginScan({ serviceUuids: [], allowDuplicates: false })).toThrow(
      /Central is closed/,
    )

    resolveShutdown({ ownerClosed: true })
    await expect(first).resolves.toBeUndefined()
    expect(central.isClosed).toBe(true)

    expect(() => central.beginScan({ serviceUuids: [], allowDuplicates: false })).toThrow(
      /Central is closed/,
    )
    await expect(central.close()).resolves.toBeUndefined()
    expect(shutdown).toHaveBeenCalledTimes(1)
  })

  it('clears the in-flight guard when shutdown is refused, so close can be retried', async () => {
    const shutdown = jest.fn(async () => {
      throw { tag: 'Busy' }
    })
    mockControl.central = makeCentral(startedOwner(), { shutdownReceipt: shutdown })

    const { central } = await createStartedCentral()
    await expect(central.close()).rejects.toMatchObject({
      failure: {
        domain: 'lifecycle',
        code: 'central.busy',
        message: 'Central operation is already in progress.',
      },
    })
    expect(central.isClosed).toBe(false)

    // A close request keeps admission closed even when the shutdown itself is retryable.
    expect(() => central.beginScan({ serviceUuids: [], allowDuplicates: false })).toThrow(
      /Central is closed/,
    )

    shutdown.mockResolvedValue({ ownerClosed: true })
    await expect(central.close()).resolves.toBeUndefined()
    expect(central.isClosed).toBe(true)
    expect(shutdown).toHaveBeenCalledTimes(2)
  })

  it('preserves an explicit native scan terminal buffered before owner close completes', async () => {
    const { ForeignScanEndReason } = require('../src/generated/bleng_ffi')
    const adv = {
      peripheral: {
        key: () => 'p-1',
        localName: () => 'DK-A',
        samePeripheral: () => false,
        beginConnect: jest.fn(),
        beginAutoConnect: jest.fn(),
      },
      localName: 'DK-A',
      advertisedServices: [],
      manufacturerData: [],
      serviceData: [],
      rssi: -50,
      connectable: true,
    }
    const scanLane = {
      isScanning: () => true,
      waitStarted: jest.fn(async () => undefined),
      cancelStart: jest.fn(async () => 0),
      nextObservations: jest.fn(async () => ({
        advertisements: [adv],
        ended: { reason: ForeignScanEndReason.Overflow, failure: undefined },
      })),
      beginStop: jest.fn(),
      detach: jest.fn(),
    }
    mockControl.central = makeCentral(startedOwner(), {
      beginScan: jest.fn(() => scanLane),
    })

    const { central } = await createStartedCentral()
    const scan = central.beginScan({ serviceUuids: [], allowDuplicates: false })
    const first = await scan.nextEvent(1_000)
    expect(first.kind).toBe('advertisement')

    await central.close()
    // The explicit Overflow terminal already buffered in the batch must not be masked by ownerClosed.
    const terminal = await scan.nextEvent(1_000)
    expect(terminal).toEqual({
      kind: 'ended',
      ended: { reason: 'overflowed', failure: undefined },
    })
    expect(scanLane.nextObservations).toHaveBeenCalledTimes(1)
  })

  it('preserves an explicit native subscription terminal when close finishes during pull', async () => {
    const { ForeignNotificationEndReason } = require('../src/generated/bleng_ffi')
    const { wrapGattSession } = require('../src/facade/gatt')
    let available = true
    let resolveBatch
    const notifications = {
      wait: jest.fn(async () => undefined),
      cancel: jest.fn(async () => 0),
      nextObservations: jest.fn(
        () =>
          new Promise((resolve) => {
            resolveBatch = resolve
          }),
      ),
      beginDisable: jest.fn(),
      detach: jest.fn(),
    }
    const session = wrapGattSession(
      {
        services: () => [
          {
            uuid: { value: '0000180d-0000-1000-8000-00805f9b34fb' },
            primary: true,
            characteristics: [
              {
                id: 1n,
                uuid: { value: '00002a37-0000-1000-8000-00805f9b34fb' },
                properties: {
                  readable: false,
                  writableWithResponse: false,
                  writableWithoutResponse: false,
                  notifiable: true,
                  indicatable: false,
                },
                descriptors: [],
              },
            ],
          },
        ],
        sameSession: () => false,
        awaitInvalidated: jest.fn(),
        beginReadCharacteristic: jest.fn(),
        beginWriteCharacteristic: jest.fn(),
        beginReadDescriptor: jest.fn(),
        beginWriteDescriptor: jest.fn(),
        beginEnableNotifications: jest.fn(() => notifications),
      },
      () => available,
    )
    const sub = session.services[0].characteristics[0].beginSubscription()
    const pending = sub.nextEvent(1_000)
    available = false
    resolveBatch({
      values: [new Uint8Array([0x42]).buffer],
      ended: ForeignNotificationEndReason.Overflow,
    })
    await expect(pending).resolves.toEqual({
      kind: 'ended',
      ended: { reason: 'overflowed' },
    })
  })
})
