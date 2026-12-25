/* eslint-disable @typescript-eslint/no-var-requires */
/**
 * Pure-JS exercise of the ubrn connection/GATT facade.
 *
 * Both generated modules are faked, so this file never loads the ubrn image and never needs a
 * device or a radio. What is checked is the facade's own projection, capability wiring and
 * `wait`/`cancel` contracts.
 */

jest.mock('../src/generated/bleng_core', () => ({
  __esModule: true,
  default: { initialize: jest.fn() },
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
  BlePhy: {
    Le1m: 0,
    Le2m: 1,
    LeCoded: 2,
  },
  CodedPhyOption: {
    NoPreferred: 0,
    S2: 1,
    S8: 2,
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

jest.mock('../src/generated/bleng_ffi', () => ({
  __esModule: true,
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
}))

const { wrapConnection } = require('../src/facade/connection')
const { wrapPeripheral } = require('../src/facade/peripheral')
const { BlengOperationError } = require('../src/operation')

const FAILURE = {
  domain: 1,
  code: 'bleng.dispatch_rejected.not_supported',
  message: 'The platform does not support this operation.',
}

const FAILURE_INFO = {
  domain: 'submission',
  code: 'bleng.dispatch_rejected.not_supported',
  message: 'The platform does not support this operation.',
  platform: undefined,
}

function ffiError(failure = FAILURE) {
  return { tag: 'Operation', inner: { failure } }
}

function expectBlengThrow(fn, failure = FAILURE_INFO) {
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
const CANCEL_ALREADY_TERMINAL = 1

function makeOperation(value = undefined) {
  return {
    wait: jest.fn(async () => value),
    cancel: jest.fn(async () => CANCEL_REQUESTED),
  }
}

function makeFailingOperation(error = ffiError()) {
  return {
    wait: jest.fn(async () => {
      throw error
    }),
    cancel: jest.fn(async () => CANCEL_REQUESTED),
  }
}

function makeBond(
  state,
  progress = { tag: 'State', inner: { state: 1, ended: false } },
) {
  const operation = makeOperation(state)
  operation.nextState = jest.fn(async () => progress)
  return operation
}

function makeNotifications(overrides = {}) {
  return {
    wait: jest.fn(async () => 1),
    cancel: jest.fn(async () => CANCEL_REQUESTED),
    nextObservations: jest.fn(async () => ({ values: [new Uint8Array([9, 9]).buffer] })),
    beginDisable: jest.fn(() => makeOperation()),
    detach: jest.fn(),
    ...overrides,
  }
}

function makeConnect(connection) {
  return {
    wait: jest.fn(async () => {
      if (connection === undefined) {
        throw ffiError()
      }
      return connection
    }),
    cancel: jest.fn(async () => CANCEL_REQUESTED),
  }
}

function makePeripheral(overrides = {}) {
  const peripheral = {
    key: () => 'peer-key',
    localName: () => 'Fixture',
    samePeripheral: (other) => other === peripheral,
    beginConnect: jest.fn(() => makeConnect()),
    ...overrides,
  }
  return peripheral
}

function makeConnection(overrides = {}) {
  const connection = {
    localName: () => 'Fixture',
    isConnected: () => true,
    sameConnection: (other) => other === connection,
    awaitEnd: jest.fn(async () => ({ reason: 0 })),
    beginDisconnect: jest.fn(() => makeOperation()),
    beginDiscoverGatt: jest.fn(() => makeOperation()),
    beginReadRssi: jest.fn(() => makeOperation(-47)),
    beginQueryMtu: jest.fn(() =>
      makeOperation({ mtu: 23, maximumWriteWithResponse: 20, maximumWriteWithoutResponse: 20 }),
    ),
    beginRequestMtu: jest.fn(() =>
      makeOperation({ mtu: 247, maximumWriteWithResponse: 244, maximumWriteWithoutResponse: 244 }),
    ),
    beginQueryPhy: jest.fn(() => makeOperation({ txPhy: 0, rxPhy: 0 })),
    beginRequestPhy: jest.fn(() => makeOperation({ txPhy: 1, rxPhy: 1 })),
    beginSetConnectionPriority: jest.fn(() => makeOperation()),
    beginCreateBond: jest.fn(() => makeBond(2)),
    beginRemoveBond: jest.fn(() => makeBond(0)),
    beginRefreshGattCache: jest.fn(() => makeOperation()),
    ...overrides,
  }
  return connection
}

function connectThrough(connection, overrides = {}) {
  const peripheral = makePeripheral({
    beginConnect: jest.fn(() => makeConnect(connection)),
    ...overrides,
  })
  return wrapPeripheral(peripheral)
}

describe('connect', () => {
  it('returns the operation handle and binds one-shot vs auto-connect', () => {
    const peripheral = makePeripheral()
    const facade = wrapPeripheral(peripheral)

    expect(typeof facade.beginConnect().wait).toBe('function')
    expect(peripheral.beginConnect).toHaveBeenLastCalledWith(false)

    expect(typeof facade.beginAutoConnect().wait).toBe('function')
    expect(peripheral.beginConnect).toHaveBeenLastCalledWith(true)
  })

  it('throws BlengOperationError for a refused connect submission', () => {
    const peripheral = makePeripheral({
      beginConnect: jest.fn(() => {
        throw ffiError()
      }),
    })

    expectBlengThrow(() => wrapPeripheral(peripheral).beginConnect())
  })

  it('projects a successful connect wait into a BlengConnection facade', async () => {
    const generated = makeConnection()
    const op = connectThrough(generated).beginConnect()

    const connection = await op.wait(1_000)

    expect(connection.localName).toBe('Fixture')
    expect(connection.isConnected).toBe(true)
    expect(await connection.awaitEnd(1_000)).toEqual({
      reason: 'requested',
      failure: undefined,
    })
  })

  it('rejects a failed connect wait with BlengOperationError', async () => {
    const op = connectThrough(undefined).beginConnect()

    await expect(op.wait(1_000)).rejects.toMatchObject({ failure: FAILURE_INFO })
  })

  it('maps the connection cancel receipt', async () => {
    const op = connectThrough(makeConnection()).beginConnect()

    await expect(op.cancel()).resolves.toBe('requested')
  })

  it('keeps owner-scoped identity through sameConnection', () => {
    const generated = makeConnection()
    const first = wrapConnection(generated)
    const second = wrapConnection(generated)
    const unrelated = wrapConnection(makeConnection())

    expect(first.sameConnection(second)).toBe(true)
    expect(first.sameConnection(unrelated)).toBe(false)
  })

  it('rejects a failed link end with BlengOperationError', async () => {
    const generated = makeConnection({
      awaitEnd: jest.fn(async () => {
        throw ffiError()
      }),
    })
    const connection = wrapConnection(generated)

    await expect(connection.awaitEnd(1_000)).rejects.toMatchObject({ failure: FAILURE_INFO })
  })
})

describe('disconnect', () => {
  it('submits and waits for the disconnect operation', async () => {
    const generated = makeConnection()
    const connection = wrapConnection(generated)

    const op = connection.beginDisconnect()
    await expect(op.wait(1_000)).resolves.toBeUndefined()
    await expect(op.cancel()).resolves.toBe('requested')
  })

  it('throws on refused disconnect submission and rejects on failed wait', async () => {
    const refused = wrapConnection(
      makeConnection({
        beginDisconnect: jest.fn(() => {
          throw ffiError()
        }),
      }),
    )
    expectBlengThrow(() => refused.beginDisconnect())

    const failed = wrapConnection(
      makeConnection({
        beginDisconnect: jest.fn(() => makeFailingOperation()),
      }),
    )
    await expect(failed.beginDisconnect().wait(1_000)).rejects.toMatchObject({
      failure: FAILURE_INFO,
    })
  })
})

describe('GATT discovery and capabilities', () => {
  const CHAR_ID = 20n
  const DESC_ID = 30n

  function makeTopology(readSource, descriptorSource) {
    const descriptor = {
      id: DESC_ID,
      uuid: { value: 'fff20000-0000-1000-8000-00805f9b34fb' },
    }
    const characteristic = {
      id: CHAR_ID,
      uuid: { value: 'fff30000-0000-1000-8000-00805f9b34fb' },
      properties: {
        readable: true,
        writableWithResponse: true,
        writableWithoutResponse: false,
        notifiable: true,
        indicatable: false,
      },
      descriptors: [descriptor],
    }
    const service = {
      id: 10n,
      uuid: { value: 'fff00000-0000-1000-8000-00805f9b34fb' },
      primary: true,
      characteristics: [characteristic],
    }
    const session = {
      sameSession: (other) => other === session,
      awaitInvalidated: jest.fn().mockResolvedValue(undefined),
      services: () => [service],
      beginReadCharacteristic: jest.fn(() => makeOperation(readSource)),
      beginWriteCharacteristic: jest.fn(() => makeOperation()),
      beginEnableNotifications: jest.fn(() => {
        throw ffiError()
      }),
      beginReadDescriptor: jest.fn(() => makeOperation(descriptorSource)),
      beginWriteDescriptor: jest.fn(() => makeOperation()),
    }
    return { session, service, characteristic, descriptor }
  }

  function discover(session) {
    const connection = wrapConnection(makeConnection({
      beginDiscoverGatt: () => makeOperation(session),
    }))
    return connection.beginDiscoverGatt().wait()
  }

  it('can wait again on the same GATT generation after a deadline and after invalidation', async () => {
    const native = makeTopology().session
    native.awaitInvalidated.mockRejectedValueOnce(ffiError({
      domain: 3, code: 'bleng.timeout', message: 'GATT observation timed out',
    }))
    const session = await discover(native)

    const first = session.awaitInvalidated(25)
    await expect(first).rejects.toBeInstanceOf(BlengOperationError)
    await expect(first).rejects.toMatchObject({
      domain: 'observation', code: 'bleng.timeout', isTimeout: true, message: 'GATT observation timed out',
    })
    await expect(session.awaitInvalidated()).resolves.toBeUndefined()
    await expect(session.awaitInvalidated(1)).resolves.toBeUndefined()
    expect(native.awaitInvalidated.mock.calls).toEqual([[25], [10_000], [1]])
  })

  it('validates the invalidation wait budget before calling native', async () => {
    const native = makeTopology().session
    const session = await discover(native)

    for (const timeout of [0, 1.5, 86_400_001]) {
      await expect(session.awaitInvalidated(timeout)).rejects.toMatchObject({
        failure: { domain: 'input', code: 'invalid_timeout' },
      })
    }
    expect(native.awaitInvalidated).not.toHaveBeenCalled()
  })

  it('reports an unexpected invalidation failure through the GATT bridge error', async () => {
    const native = makeTopology().session
    native.awaitInvalidated.mockRejectedValueOnce(new Error('unexpected native error'))
    const session = await discover(native)

    await expect(session.awaitInvalidated()).rejects.toMatchObject({
      failure: { domain: 'delivery', code: 'bridge_failure', message: 'Native GATT bridge failed.' },
    })
  })

  it('projects services and characteristics with stable ids and copied values', async () => {
    const readSource = new Uint8Array([0x42, 0x6c, 0x65]).buffer
    const descriptorSource = new Uint8Array([0x00, 0x00]).buffer
    const topology = makeTopology(readSource, descriptorSource)
    const generated = makeConnection({
      beginDiscoverGatt: jest.fn(() => makeOperation(topology.session)),
    })
    const connection = wrapConnection(generated)

    const session = await connection.beginDiscoverGatt().wait(1_000)
    expect(session).toBeDefined()
    expect(session.sameSession(session)).toBe(true)
    expect(session.sameSession(makeTopology(new ArrayBuffer(0), new ArrayBuffer(0)).session)).toBe(
      false,
    )

    const services = session.services
    expect(services).toHaveLength(1)
    expect(services[0].uuid).toBe('fff00000-0000-1000-8000-00805f9b34fb')
    expect(services[0].kind).toBe('primary')
    // Stable: the same discovered capability answers the same id every time.
    expect(services[0].uuid).toBe(services[0].uuid)

    const characteristics = services[0].characteristics
    expect(characteristics).toHaveLength(1)
    expect(characteristics[0].uuid).toBe('fff30000-0000-1000-8000-00805f9b34fb')
    expect(characteristics[0].properties).toEqual({
      readable: true,
      writableWithResponse: true,
      writableWithoutResponse: false,
      notifiable: true,
      indicatable: false,
    })

    const value = await characteristics[0].beginRead().wait(1_000)
    expect(topology.session.beginReadCharacteristic).toHaveBeenCalledWith(CHAR_ID)
    expect(value).toBeInstanceOf(Uint8Array)
    expect(value.buffer).not.toBe(readSource)
    expect(value).toEqual(new Uint8Array([0x42, 0x6c, 0x65]))

    // The projection owns its bytes: mutating the native source cannot change the result.
    new Uint8Array(readSource)[0] = 0xff
    expect(value).toEqual(new Uint8Array([0x42, 0x6c, 0x65]))

    const descriptors = characteristics[0].descriptors
    expect(descriptors).toHaveLength(1)
    expect(descriptors[0].uuid).toBe('fff20000-0000-1000-8000-00805f9b34fb')

    const descriptorValue = await descriptors[0].beginRead().wait(1_000)
    expect(topology.session.beginReadDescriptor).toHaveBeenCalledWith(CHAR_ID, DESC_ID)
    expect(descriptorValue).toEqual(new Uint8Array([0x00, 0x00]))
    expect(descriptorValue.buffer).not.toBe(descriptorSource)
  })

  it('copies written bytes and maps the public write type', async () => {
    const topology = makeTopology(new Uint8Array([]).buffer, new Uint8Array([]).buffer)
    const connection = wrapConnection(
      makeConnection({
        beginDiscoverGatt: jest.fn(() => makeOperation(topology.session)),
      }),
    )
    const session = await connection.beginDiscoverGatt().wait(1_000)
    const characteristic = session.services[0].characteristics[0]
    const descriptor = characteristic.descriptors[0]

    const writeBytes = new Uint8Array([1, 2, 3]).buffer
    const writeOp = characteristic.beginWrite(writeBytes, 'withResponse')
    const [charId, written, writeType] = topology.session.beginWriteCharacteristic.mock.calls[0]
    expect(charId).toBe(CHAR_ID)
    expect(written).not.toBe(writeBytes)
    expect(new Uint8Array(written)).toEqual(new Uint8Array([1, 2, 3]))
    expect(writeType).toBe(0)
    await expect(writeOp.wait(1_000)).resolves.toBeUndefined()

    const descriptorBytes = new Uint8Array([0x01, 0x00]).buffer
    const descriptorOp = descriptor.beginWrite(descriptorBytes)
    const [dCharId, descId, descriptorWritten] =
      topology.session.beginWriteDescriptor.mock.calls[0]
    expect(dCharId).toBe(CHAR_ID)
    expect(descId).toBe(DESC_ID)
    expect(descriptorWritten).not.toBe(descriptorBytes)
    expect(new Uint8Array(descriptorWritten)).toEqual(new Uint8Array([0x01, 0x00]))
    await expect(descriptorOp.wait(1_000)).resolves.toBeUndefined()
  })

  describe('shared facade contract: notification batches', () => {
    const { notifications: spec } = require('../../../testkits/facade-contract.json')
    const { ForeignNotificationEndReason: End } = require('../src/generated/bleng_ffi')
    const { limit, pollMs, payload } = spec
    let native, lane

    beforeEach(async () => {
      native = makeNotifications({ nextObservations: jest.fn() })
      const topology = makeTopology(new ArrayBuffer(0), new ArrayBuffer(0))
      topology.session.beginEnableNotifications.mockReturnValue(native)
      const connection = wrapConnection(makeConnection({
        beginDiscoverGatt: () => makeOperation(topology.session),
      }))
      const session = await connection.beginDiscoverGatt().wait()
      lane = session.services[0].characteristics[0].beginSubscription()
      await lane.waitUntilEnabled()
    })

    it.each(spec.bursts)('drains $values values before the end', async ({ values, sizes }) => {
      const expected = Array.from({ length: values }, (_, i) => i)
      const queue = expected.map((i) => Uint8Array.of(i).buffer)
      native.nextObservations.mockImplementation(async (max) => {
        const batch = queue.splice(0, max)
        return { values: batch, ended: batch.length < max ? End.GattInvalidated : undefined }
      })
      const seen = []
      for await (const event of lane.events({ timeoutMs: pollMs })) {
        seen.push(event.kind === 'value' ? event.value[0] : event.ended.reason)
        if (seen.length > values + 1) throw new Error('Unexpected extra notification')
      }
      expect(seen).toEqual([...expected, spec.end])
      expect(native.nextObservations.mock.calls).toEqual(sizes.map(() => [limit, pollMs]))
      expect(native.detach).not.toHaveBeenCalled()
    })

    it('retries idle between full and partial batches without recopying the tail', async () => {
      const { FailureDomain } = require('../src/generated/bleng_core')
      const values = Array.from({ length: limit }, (_, i) => Uint8Array.of(i).buffer)
      const copy = jest.spyOn(values[limit - 1], 'slice')
      native.nextObservations.mockResolvedValueOnce({ values })
        .mockRejectedValueOnce(ffiError({ ...spec.idle, domain: FailureDomain.Observation }))
        .mockResolvedValueOnce({ values: [Uint8Array.of(limit).buffer], ended: End.GattInvalidated })
      const seen = []
      for await (const event of lane.events({ timeoutMs: pollMs })) {
        seen.push(event.kind === 'value' ? event.value[0] : event.ended.reason)
      }
      expect(seen).toEqual([...Array.from({ length: limit + 1 }, (_, i) => i), spec.end])
      expect(copy).toHaveBeenCalledTimes(1)
      expect(native.nextObservations.mock.calls).toEqual(Array(3).fill([limit, pollMs]))
    })

    it('isolates repeated byte windows and keeps the unread tail across invalid waits', async () => {
      const source = Uint8Array.of(77, ...payload, 88).subarray(1, 1 + payload.length)
      native.nextObservations.mockResolvedValueOnce({ values: [source, source, new ArrayBuffer(0)] })
      const first = await lane.nextEvent(pollMs)
      expect([...first.value]).toEqual(payload)
      first.value.fill(1)
      expect([...source]).toEqual(payload)
      source.fill(2)
      await expect(lane.nextEvent(0)).rejects.toMatchObject({ code: 'invalid_timeout' })
      expect([...(await lane.nextEvent(pollMs)).value]).toEqual(payload)
      expect((await lane.nextEvent(pollMs)).value).toHaveLength(0)
      expect(native.nextObservations).toHaveBeenCalledTimes(1)
    })

    it('rejects an overlapping pull before a later batch can overtake the first', async () => {
      let finish
      native.nextObservations
        .mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
        .mockResolvedValueOnce({ values: [Uint8Array.of(3).buffer] })
      const first = lane.nextEvent(pollMs)
      const other = lane.nextEvent(pollMs)
      finish({ values: [Uint8Array.of(1).buffer, Uint8Array.of(2).buffer] })
      await expect(other).rejects.toMatchObject({ failure: spec.busy })
      expect((await first).value[0]).toBe(1)
      expect((await lane.nextEvent(pollMs)).value[0]).toBe(2)
      expect((await lane.nextEvent(pollMs)).value[0]).toBe(3)
      expect(native.nextObservations).toHaveBeenCalledTimes(2)
    })

    it('discards an unread tail and its end on detach, without disabling', async () => {
      native.nextObservations.mockResolvedValueOnce({
        values: [Uint8Array.of(1).buffer, Uint8Array.of(2).buffer], ended: End.GattInvalidated,
      })
      expect((await lane.nextEvent()).value[0]).toBe(1)
      lane.detach()
      await expect(lane.nextEvent()).rejects.toMatchObject({ failure: spec.detached })
      expect(native.nextObservations).toHaveBeenCalledTimes(1)
      expect(native.beginDisable).not.toHaveBeenCalled()
    })

    it('return discards a pending notification without disabling', async () => {
      let finish
      native.nextObservations.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
      const iterator = lane.events({ timeoutMs: 10 })[Symbol.asyncIterator]()
      const pending = iterator.next()
      const closing = iterator.return()
      finish({ values: [Uint8Array.of(1).buffer] })
      await expect(pending).resolves.toEqual({ done: true, value: undefined })
      await expect(closing).resolves.toMatchObject({ done: true })
      expect(native.nextObservations.mock.calls).toEqual([[limit, 10]])
      expect(native.detach).toHaveBeenCalledTimes(1)
      expect(native.beginDisable).not.toHaveBeenCalled()
    })

    it('drops a late batch before copying its payload', async () => {
      let finish
      native.nextObservations.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
      const pending = lane.nextEvent(pollMs)
      lane.detach()
      const bytes = Uint8Array.from(payload).buffer
      const copy = jest.spyOn(bytes, 'slice')
      finish({ values: [bytes], ended: End.ConnectionClosed })
      await expect(pending).rejects.toMatchObject({ failure: spec.detached })
      expect(copy).not.toHaveBeenCalled()
      expect(native.detach).toHaveBeenCalledTimes(1)
      expect(native.beginDisable).not.toHaveBeenCalled()
    })

    it('distinguishes a broken empty batch from an overflow terminal', async () => {
      native.nextObservations.mockResolvedValueOnce({ values: [] })
        .mockResolvedValueOnce({ values: [], ended: End.Overflow })
      await expect(lane.nextEvent()).rejects.toMatchObject({ failure: spec.emptyBatch })
      await expect(lane.nextEvent()).resolves.toMatchObject({
        kind: 'ended', ended: { reason: spec.overflow.ffi },
      })
    })
  })

  it('projects the spec subscription lane on a characteristic', async () => {
    const notifications = makeNotifications()
    const topology = makeTopology(new ArrayBuffer(0), new ArrayBuffer(0))
    topology.session.beginEnableNotifications = jest.fn(() => notifications)

    const session = await wrapConnection(
      makeConnection({
        beginDiscoverGatt: jest.fn(() => makeOperation(topology.session)),
      }),
    ).beginDiscoverGatt().wait(1_000)
    const characteristic = session.services[0].characteristics[0]

    const subscription = characteristic.beginSubscription('requireIndication')
    expect(topology.session.beginEnableNotifications).toHaveBeenCalledWith(CHAR_ID, 2)

    await expect(subscription.waitUntilEnabled(1_000)).resolves.toBe('indication')
    await expect(subscription.cancelEnable()).resolves.toBe('requested')
    expect(notifications.cancel).toHaveBeenCalledTimes(1)

    const event = await subscription.nextEvent(1_000)
    expect(event.kind).toBe('value')
    expect(event.value).toBeInstanceOf(Uint8Array)
    expect(event.value).toEqual(new Uint8Array([9, 9]))

    expect(notifications.nextObservations).toHaveBeenLastCalledWith(64, 1_000)

    notifications.nextObservations.mockResolvedValueOnce({ values: [], ended: 1 })
    await expect(subscription.nextEvent(1_000)).resolves.toEqual({
      kind: 'ended',
      ended: { reason: 'connectionClosed' },
    })

    // One crossing carries a burst: the rest is served without another native pull.
    notifications.nextObservations.mockResolvedValueOnce({
      values: [new Uint8Array([1]).buffer, new Uint8Array([2]).buffer],
      ended: 4,
    })
    const calls = notifications.nextObservations.mock.calls.length
    expect(new Uint8Array((await subscription.nextEvent(1_000)).value)).toEqual(new Uint8Array([1]))
    expect(new Uint8Array((await subscription.nextEvent(1_000)).value)).toEqual(new Uint8Array([2]))
    await expect(subscription.nextEvent(1_000)).resolves.toEqual({
      kind: 'ended',
      ended: { reason: 'gattInvalidated' },
    })
    expect(notifications.nextObservations.mock.calls.length).toBe(calls + 1)

    // An empty batch with no end reason is a bridge fault, not a guess.
    notifications.nextObservations.mockResolvedValueOnce({ values: [] })
    await expect(subscription.nextEvent(1_000)).rejects.toMatchObject({
      failure: {
        domain: 'delivery',
        code: 'bridge_failure',
        message: 'Native GATT bridge failed.',
      },
    })

    // A rejected observation pull rejects with BlengOperationError.
    notifications.nextObservations.mockRejectedValueOnce(ffiError())
    await expect(subscription.nextEvent(1_000)).rejects.toMatchObject({ failure: FAILURE_INFO })

    await expect(subscription.beginDisable().wait(1_000)).resolves.toBeUndefined()

    subscription.detach()
    expect(notifications.detach).toHaveBeenCalledTimes(1)
  })

  it('validates timeoutMs before popping buffered notifications and fails closed on owner retirement', async () => {
    const notifications = makeNotifications({
      nextObservations: jest.fn(async () => ({
        values: [
          new Uint8Array([1]).buffer,
          new Uint8Array([2]).buffer,
          new Uint8Array([3]).buffer,
        ],
      })),
    })
    const topology = makeTopology(new ArrayBuffer(0), new ArrayBuffer(0))
    topology.session.beginEnableNotifications = jest.fn(() => notifications)

    let ownerAlive = true
    const session = await wrapConnection(
      makeConnection({
        beginDiscoverGatt: jest.fn(() => makeOperation(topology.session)),
      }),
      () => ownerAlive,
    ).beginDiscoverGatt().wait(1_000)
    const characteristic = session.services[0].characteristics[0]
    const subscription = characteristic.beginSubscription('platformDefault')

    // Pull first item so [2] and [3] remain buffered in JS.
    expect(new Uint8Array((await subscription.nextEvent(1_000)).value)).toEqual(new Uint8Array([1]))

    // Invalid timeouts must reject BEFORE popping [2].
    for (const badTimeout of [0, -10, 2.5, Number.POSITIVE_INFINITY, 86_400_001]) {
      await expect(subscription.nextEvent(badTimeout)).rejects.toMatchObject({
        failure: { domain: 'input', code: 'invalid_timeout' },
      })
    }
    expect(new Uint8Array((await subscription.nextEvent(1_000)).value)).toEqual(new Uint8Array([2]))

    // Owner retirement must clear [3] and return ownerClosed immediately without another native pull.
    ownerAlive = false
    await expect(subscription.nextEvent(1_000)).resolves.toEqual({
      kind: 'ended',
      ended: { reason: 'ownerClosed' },
    })
    expect(notifications.nextObservations).toHaveBeenCalledTimes(1)
  })

  it('throws on read/write/descriptor refusals and rejects on wait failures', async () => {
    const topology = makeTopology(new Uint8Array([1]).buffer, new Uint8Array([2]).buffer)
    topology.session.beginReadCharacteristic = jest.fn(() => {
      throw ffiError()
    })
    topology.session.beginWriteCharacteristic = jest.fn(() => makeFailingOperation())
    topology.session.beginReadDescriptor = jest.fn(() => makeFailingOperation())
    topology.session.beginWriteDescriptor = jest.fn(() => {
      throw ffiError()
    })

    const session = await wrapConnection(
      makeConnection({
        beginDiscoverGatt: jest.fn(() => makeOperation(topology.session)),
      }),
    ).beginDiscoverGatt().wait(1_000)
    const characteristic = session.services[0].characteristics[0]
    const descriptor = characteristic.descriptors[0]

    expectBlengThrow(() => characteristic.beginRead())
    expectBlengThrow(() => descriptor.beginWrite(new Uint8Array([]).buffer))
    await expect(
      characteristic.beginWrite(new Uint8Array([]).buffer, 'withoutResponse').wait(1_000),
    ).rejects.toMatchObject({ failure: FAILURE_INFO })
    await expect(descriptor.beginRead().wait(1_000)).rejects.toMatchObject({
      failure: FAILURE_INFO,
    })
  })

  it('rejects non-byte inputs in characteristic and descriptor beginWrite before native calls', async () => {
    const topology = makeTopology(new Uint8Array([1]).buffer, new Uint8Array([2]).buffer)
    const session = await wrapConnection(
      makeConnection({
        beginDiscoverGatt: jest.fn(() => makeOperation(topology.session)),
      }),
    ).beginDiscoverGatt().wait(1_000)
    const characteristic = session.services[0].characteristics[0]
    const descriptor = characteristic.descriptors[0]

    for (const bad of ['hello', 255, {}, [1, 2, 3], null, undefined]) {
      expect(() => characteristic.beginWrite(bad, 'withResponse')).toThrow(
        expect.objectContaining({
          failure: expect.objectContaining({ domain: 'input', code: 'invalid_value' }),
        }),
      )
      expect(() => descriptor.beginWrite(bad)).toThrow(
        expect.objectContaining({
          failure: expect.objectContaining({ domain: 'input', code: 'invalid_value' }),
        }),
      )
    }
    expect(topology.session.beginWriteCharacteristic).not.toHaveBeenCalled()
    expect(topology.session.beginWriteDescriptor).not.toHaveBeenCalled()
  })
})

describe('link operations', () => {
  it('projects RSSI', async () => {
    const connection = wrapConnection(makeConnection())
    await expect(connection.beginReadRssi().wait(1_000)).resolves.toBe(-47)
  })

  it('projects MTU query and request, forwarding the requested size', async () => {
    const generated = makeConnection()
    const connection = wrapConnection(generated)

    const queried = await connection.beginQueryMtu().wait(1_000)
    expect(queried).toEqual({
      mtu: 23,
      maximumWriteWithResponse: 20,
      maximumWriteWithoutResponse: 20,
    })

    const requested = connection.beginRequestMtu(185)
    expect(generated.beginRequestMtu).toHaveBeenCalledWith(185)
    await expect(requested.wait(1_000)).resolves.toEqual({
      mtu: 247,
      maximumWriteWithResponse: 244,
      maximumWriteWithoutResponse: 244,
    })
  })

  it('maps connection priority into the generated enum', async () => {
    const generated = makeConnection()
    const connection = wrapConnection(generated)

    for (const [name, value] of [
      ['balanced', 0],
      ['high', 1],
      ['lowPower', 2],
    ]) {
      const op = connection.beginSetConnectionPriority(name)
      expect(generated.beginSetConnectionPriority).toHaveBeenLastCalledWith(value)
      await expect(op.wait(1_000)).resolves.toBeUndefined()
    }
  })

  it('projects GATT cache refresh', async () => {
    const connection = wrapConnection(makeConnection())
    await expect(connection.beginGattCacheRefresh().wait(1_000)).resolves.toBeUndefined()
  })

  it('projects bond, bond progress and remove-bond', async () => {
    const generated = makeConnection()
    const connection = wrapConnection(generated)

    const bond = connection.beginBond('123456')
    expect(generated.beginCreateBond).toHaveBeenCalledWith('123456')
    await expect(bond.wait(1_000)).resolves.toBe('bonded')
    await expect(bond.nextState(1_000)).resolves.toEqual({
      kind: 'state',
      state: 'bonding',
      ended: false,
    })

    const remove = connection.beginRemoveBond()
    expect(generated.beginRemoveBond).toHaveBeenCalledTimes(1)
    await expect(remove.wait(1_000)).resolves.toBe('none')
  })

  it('throws on bond refusals and rejects on bond wait failures', async () => {
    const refused = wrapConnection(
      makeConnection({
        beginCreateBond: jest.fn(() => {
          throw ffiError()
        }),
      }),
    )
    expectBlengThrow(() => refused.beginBond())

    const failed = wrapConnection(
      makeConnection({
        beginCreateBond: jest.fn(() => makeFailingOperation()),
      }),
    )
    await expect(failed.beginBond().wait(1_000)).rejects.toMatchObject({
      failure: FAILURE_INFO,
    })
  })
})

describe('cancel receipts', () => {
  it('returns every cancel answer as a typed outcome, not a failure', async () => {
    const operation = makeOperation()
    operation.cancel = jest.fn(async () => CANCEL_ALREADY_TERMINAL)
    const connection = wrapConnection(
      makeConnection({
        beginDisconnect: jest.fn(() => operation),
      }),
    )

    await expect(connection.beginDisconnect().cancel()).resolves.toBe('alreadyTerminal')
  })

  it('rejects a real cancel fault with BlengOperationError', async () => {
    const operation = makeOperation()
    operation.cancel = jest.fn(async () => {
      throw ffiError()
    })
    const connection = wrapConnection(
      makeConnection({
        beginDisconnect: jest.fn(() => operation),
      }),
    )

    await expect(connection.beginDisconnect().cancel()).rejects.toMatchObject({
      failure: FAILURE_INFO,
    })
  })

  it('projects a GATT read cancel receipt', async () => {
    const read = makeOperation(new Uint8Array([1]).buffer)
    const session = {
      sameSession: () => true,
      awaitInvalidated: jest.fn().mockResolvedValue(undefined),
      services: () => [
        {
          id: 10n,
          uuid: { value: 'fff00000' },
          primary: true,
          characteristics: [
            {
              id: 20n,
              uuid: { value: 'fff30000' },
              properties: {
                readable: true,
                writableWithResponse: false,
                writableWithoutResponse: false,
                notifiable: false,
                indicatable: false,
              },
              descriptors: [],
            },
          ],
        },
      ],
      beginReadCharacteristic: jest.fn(() => read),
      beginWriteCharacteristic: jest.fn(() => {
        throw ffiError()
      }),
      beginEnableNotifications: jest.fn(() => {
        throw ffiError()
      }),
      beginReadDescriptor: jest.fn(() => {
        throw ffiError()
      }),
      beginWriteDescriptor: jest.fn(() => {
        throw ffiError()
      }),
    }
    const discovered = await wrapConnection(
      makeConnection({
        beginDiscoverGatt: jest.fn(() => makeOperation(session)),
      }),
    ).beginDiscoverGatt().wait(1_000)
    const characteristic = discovered.services[0].characteristics[0]

    await expect(characteristic.beginRead().cancel()).resolves.toBe('requested')
  })
})

describe('connection PHY', () => {
  it('queries and requests PHY and validates empty masks before native crossing', async () => {
    const generated = makeConnection()
    const connection = wrapConnection(generated)

    await expect(connection.beginQueryPhy().wait(1_000)).resolves.toEqual({
      txPhy: 'le1m',
      rxPhy: 'le1m',
    })

    const pref = {
      tx: { le1m: false, le2m: true, leCoded: false },
      rx: { le1m: false, le2m: true, leCoded: false },
      codedOption: 'noPreferred',
    }
    await expect(connection.beginRequestPhy(pref).wait(1_000)).resolves.toEqual({
      txPhy: 'le2m',
      rxPhy: 'le2m',
    })
    expect(generated.beginRequestPhy).toHaveBeenCalledWith({
      tx: { le1m: false, le2m: true, leCoded: false },
      rx: { le1m: false, le2m: true, leCoded: false },
      codedOption: 0,
    })

    expectBlengThrow(
      () =>
        connection.beginRequestPhy({
          tx: { le1m: false, le2m: false, leCoded: false },
          rx: { le1m: false, le2m: true, leCoded: false },
          codedOption: 'noPreferred',
        }),
      expect.objectContaining({ domain: 'input', code: 'invalid_phy' }),
    )
    expect(generated.beginRequestPhy).toHaveBeenCalledTimes(1)
  })
})
