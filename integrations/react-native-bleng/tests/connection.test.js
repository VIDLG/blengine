/* eslint-disable @typescript-eslint/no-var-requires */
/**
 * Pure-JS exercise of the ubrn connection/GATT facade.
 *
 * Both generated modules are faked, so this file never loads the ubrn image and never needs a
 * device or a radio. What is checked is the facade's own projection, capability wiring and
 * `wait`/`cancel` receipts.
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
  return {
    key: () => 'peer-key',
    localName: () => 'Fixture',
    beginConnect: jest.fn(() => makeConnect()),
    ...overrides,
  }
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
  it('returns the spec connect submission and binds one-shot vs auto-connect', () => {
    const peripheral = makePeripheral()
    const facade = wrapPeripheral(peripheral)

    expect(facade.beginConnect()).toMatchObject({ connect: expect.anything() })
    expect(peripheral.beginConnect).toHaveBeenLastCalledWith(false)

    expect(facade.beginAutoConnect()).toMatchObject({ connect: expect.anything() })
    expect(peripheral.beginConnect).toHaveBeenLastCalledWith(true)
  })

  it('projects a refused connect submission as the typed failure', () => {
    const peripheral = makePeripheral({
      beginConnect: jest.fn(() => {
        throw ffiError()
      }),
    })

    expect(wrapPeripheral(peripheral).beginConnect()).toEqual({
      failure: FAILURE_INFO,
    })
  })

  it('projects a successful connect wait into a BlengConnection facade', async () => {
    const generated = makeConnection()
    const submission = connectThrough(generated).beginConnect()

    const result = await submission.connect.wait(1_000)

    expect(result.connection.localName()).toBe('Fixture')
    expect(result.connection.isConnected()).toBe(true)
    expect(await result.connection.awaitEnd(1_000)).toEqual({
      ended: { reason: 'requested', failure: undefined },
    })
  })

  it('projects a failed connect wait as data', async () => {
    const submission = connectThrough(undefined).beginConnect()

    await expect(submission.connect.wait(1_000)).resolves.toEqual({
      failure: FAILURE_INFO,
    })
  })

  it('maps the one connection cancel receipt', async () => {
    const submission = connectThrough(makeConnection()).beginConnect()

    await expect(submission.connect.cancel()).resolves.toEqual({ outcome: 'requested' })
  })

  it('keeps owner-scoped identity through sameConnection', () => {
    const generated = makeConnection()
    const first = wrapConnection(generated)
    const second = wrapConnection(generated)
    const unrelated = wrapConnection(makeConnection())

    expect(first.sameConnection(second)).toBe(true)
    expect(first.sameConnection(unrelated)).toBe(false)
  })

  it('projects a failed link end as data', async () => {
    const generated = makeConnection({
      awaitEnd: jest.fn(async () => {
        throw ffiError()
      }),
    })
    const connection = wrapConnection(generated)

    await expect(connection.awaitEnd(1_000)).resolves.toEqual({ failure: FAILURE_INFO })
  })
})

describe('disconnect', () => {
  it('submits and waits for the disconnect receipt', async () => {
    const generated = makeConnection()
    const connection = wrapConnection(generated)

    const submission = connection.beginDisconnect()
    expect(submission.disconnect).toBeDefined()
    await expect(submission.disconnect.wait(1_000)).resolves.toEqual({})
    await expect(submission.disconnect.cancel()).resolves.toEqual({ outcome: 'requested' })
  })

  it('projects a refused disconnect submission and a failed wait', async () => {
    const refused = wrapConnection(
      makeConnection({
        beginDisconnect: jest.fn(() => {
          throw ffiError()
        }),
      }),
    )
    expect(refused.beginDisconnect()).toEqual({ failure: FAILURE_INFO })

    const failed = wrapConnection(
      makeConnection({
        beginDisconnect: jest.fn(() => makeFailingOperation()),
      }),
    )
    await expect(failed.beginDisconnect().disconnect.wait(1_000)).resolves.toEqual({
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

  it('projects services and characteristics with stable ids and copied values', async () => {
    const readSource = new Uint8Array([0x42, 0x6c, 0x65]).buffer
    const descriptorSource = new Uint8Array([0x00, 0x00]).buffer
    const topology = makeTopology(readSource, descriptorSource)
    const generated = makeConnection({
      beginDiscoverGatt: jest.fn(() => makeOperation(topology.session)),
    })
    const connection = wrapConnection(generated)

    const submission = connection.beginDiscoverGatt()
    expect(submission.discovery).toBeDefined()

    const result = await submission.discovery.wait(1_000)
    const session = result.session
    expect(session).toBeDefined()
    expect(session.sameSession(session)).toBe(true)
    expect(session.sameSession(makeTopology(new ArrayBuffer(0), new ArrayBuffer(0)).session)).toBe(
      false,
    )

    const services = session.services()
    expect(services).toHaveLength(1)
    expect(services[0].uuid()).toBe('fff00000-0000-1000-8000-00805f9b34fb')
    expect(services[0].kind()).toBe('primary')
    // Stable: the same discovered capability answers the same id every time.
    expect(services[0].uuid()).toBe(services[0].uuid())

    const characteristics = services[0].characteristics()
    expect(characteristics).toHaveLength(1)
    expect(characteristics[0].uuid()).toBe('fff30000-0000-1000-8000-00805f9b34fb')
    expect(characteristics[0].properties()).toEqual({
      readable: true,
      writableWithResponse: true,
      writableWithoutResponse: false,
      notifiable: true,
      indicatable: false,
    })

    const read = await characteristics[0].beginRead().read.wait(1_000)
    expect(topology.session.beginReadCharacteristic).toHaveBeenCalledWith(CHAR_ID)
    expect(read.value).toBeInstanceOf(ArrayBuffer)
    expect(read.value).not.toBe(readSource)
    expect(new Uint8Array(read.value)).toEqual(new Uint8Array([0x42, 0x6c, 0x65]))

    // The projection owns its bytes: mutating the native source cannot change the result.
    new Uint8Array(readSource)[0] = 0xff
    expect(new Uint8Array(read.value)).toEqual(new Uint8Array([0x42, 0x6c, 0x65]))

    const descriptors = characteristics[0].descriptors()
    expect(descriptors).toHaveLength(1)
    expect(descriptors[0].uuid()).toBe('fff20000-0000-1000-8000-00805f9b34fb')

    const descriptorRead = await descriptors[0].beginRead().read.wait(1_000)
    expect(topology.session.beginReadDescriptor).toHaveBeenCalledWith(CHAR_ID, DESC_ID)
    expect(new Uint8Array(descriptorRead.value)).toEqual(new Uint8Array([0x00, 0x00]))
    expect(descriptorRead.value).not.toBe(descriptorSource)
  })

  it('copies written bytes and maps the public write type', async () => {
    const topology = makeTopology(new Uint8Array([]).buffer, new Uint8Array([]).buffer)
    const connection = wrapConnection(
      makeConnection({
        beginDiscoverGatt: jest.fn(() => makeOperation(topology.session)),
      }),
    )
    const result = await connection.beginDiscoverGatt().discovery.wait(1_000)
    const characteristic = result.session.services()[0].characteristics()[0]
    const descriptor = characteristic.descriptors()[0]

    const writeBytes = new Uint8Array([1, 2, 3]).buffer
    const writeSubmission = characteristic.beginWrite(writeBytes, 'withResponse')
    const [charId, written, writeType] = topology.session.beginWriteCharacteristic.mock.calls[0]
    expect(charId).toBe(CHAR_ID)
    expect(written).not.toBe(writeBytes)
    expect(new Uint8Array(written)).toEqual(new Uint8Array([1, 2, 3]))
    expect(writeType).toBe(0)
    await expect(writeSubmission.write.wait(1_000)).resolves.toEqual({})

    const descriptorBytes = new Uint8Array([0x01, 0x00]).buffer
    const descriptorSubmission = descriptor.beginWrite(descriptorBytes)
    const [dCharId, descId, descriptorWritten] =
      topology.session.beginWriteDescriptor.mock.calls[0]
    expect(dCharId).toBe(CHAR_ID)
    expect(descId).toBe(DESC_ID)
    expect(descriptorWritten).not.toBe(descriptorBytes)
    expect(new Uint8Array(descriptorWritten)).toEqual(new Uint8Array([0x01, 0x00]))
    await expect(descriptorSubmission.write.wait(1_000)).resolves.toEqual({})
  })

  it('projects the spec subscription lane on a characteristic', async () => {
    const notifications = makeNotifications()
    const topology = makeTopology(new ArrayBuffer(0), new ArrayBuffer(0))
    topology.session.beginEnableNotifications = jest.fn(() => notifications)

    const result = await wrapConnection(
      makeConnection({
        beginDiscoverGatt: jest.fn(() => makeOperation(topology.session)),
      }),
    ).beginDiscoverGatt().discovery.wait(1_000)
    const characteristic = result.session.services()[0].characteristics()[0]

    const submission = characteristic.beginSubscription('requireIndication')
    expect(topology.session.beginEnableNotifications).toHaveBeenCalledWith(CHAR_ID, 2)

    const subscription = submission.notifications
    await expect(subscription.waitUntilEnabled(1_000)).resolves.toEqual({
      mode: 'indication',
    })
    await expect(subscription.cancel()).resolves.toEqual({ outcome: 'requested' })
    expect(notifications.cancel).toHaveBeenCalledTimes(1)

    const value = await subscription.nextEvent(1_000)
    expect(value.value).toBeInstanceOf(ArrayBuffer)
    expect(new Uint8Array(value.value)).toEqual(new Uint8Array([9, 9]))

    expect(notifications.nextObservations).toHaveBeenLastCalledWith(64, 1_000)

    notifications.nextObservations.mockResolvedValueOnce({ values: [], ended: 1 })
    await expect(subscription.nextEvent(1_000)).resolves.toEqual({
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
      ended: { reason: 'gattInvalidated' },
    })
    expect(notifications.nextObservations.mock.calls.length).toBe(calls + 1)

    // An empty batch with no end reason is a bridge fault, not a guess.
    notifications.nextObservations.mockResolvedValueOnce({ values: [] })
    const faulted = await subscription.nextEvent(1_000)
    expect(faulted.failure).toEqual({
      domain: 'delivery',
      code: 'bridgeFailure',
      message: 'Native GATT bridge failed.',
    })
    expect(faulted.value).toBeUndefined()

    // A rejected observation pull is projected as typed failure data.
    notifications.nextObservations.mockRejectedValueOnce(ffiError())
    await expect(subscription.nextEvent(1_000)).resolves.toEqual({ failure: FAILURE_INFO })

    const disable = subscription.beginDisable()
    expect(disable.disable).toBeDefined()
    await expect(disable.disable.wait(1_000)).resolves.toEqual({})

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
    const result = await wrapConnection(
      makeConnection({
        beginDiscoverGatt: jest.fn(() => makeOperation(topology.session)),
      }),
      () => ownerAlive,
    ).beginDiscoverGatt().discovery.wait(1_000)
    const characteristic = result.session.services()[0].characteristics()[0]
    const subscription = characteristic.beginSubscription('platformDefault').notifications

    // Pull first item so [2] and [3] remain buffered in JS.
    expect(new Uint8Array((await subscription.nextEvent(1_000)).value)).toEqual(new Uint8Array([1]))

    // Invalid timeouts must reject BEFORE popping [2].
    for (const badTimeout of [0, -10, 2.5, Number.POSITIVE_INFINITY, 86_400_001]) {
      await expect(subscription.nextEvent(badTimeout)).resolves.toMatchObject({
        failure: { domain: 'input', code: 'invalid_timeout' },
      })
    }
    expect(new Uint8Array((await subscription.nextEvent(1_000)).value)).toEqual(new Uint8Array([2]))

    // Owner retirement must clear [3] and return ownerClosed immediately without another native pull.
    ownerAlive = false
    await expect(subscription.nextEvent(1_000)).resolves.toEqual({
      ended: { reason: 'ownerClosed' },
    })
    expect(notifications.nextObservations).toHaveBeenCalledTimes(1)
  })

  it('projects read/write/descriptor refusals and failures', async () => {
    const topology = makeTopology(new Uint8Array([1]).buffer, new Uint8Array([2]).buffer)
    topology.session.beginReadCharacteristic = jest.fn(() => {
      throw ffiError()
    })
    topology.session.beginWriteCharacteristic = jest.fn(() => makeFailingOperation())
    topology.session.beginReadDescriptor = jest.fn(() => makeFailingOperation())
    topology.session.beginWriteDescriptor = jest.fn(() => {
      throw ffiError()
    })

    const result = await wrapConnection(
      makeConnection({
        beginDiscoverGatt: jest.fn(() => makeOperation(topology.session)),
      }),
    ).beginDiscoverGatt().discovery.wait(1_000)
    const characteristic = result.session.services()[0].characteristics()[0]
    const descriptor = characteristic.descriptors()[0]

    expect(characteristic.beginRead()).toEqual({ failure: FAILURE_INFO })
    expect(descriptor.beginWrite(new Uint8Array([]).buffer)).toEqual({
      failure: FAILURE_INFO,
    })
    await expect(
      characteristic.beginWrite(new Uint8Array([]).buffer, 'withoutResponse').write.wait(1_000),
    ).resolves.toEqual({ failure: FAILURE_INFO })
    await expect(descriptor.beginRead().read.wait(1_000)).resolves.toEqual({
      failure: FAILURE_INFO,
    })
  })
})

describe('link operations', () => {
  it('projects RSSI', async () => {
    const connection = wrapConnection(makeConnection())
    const submission = connection.beginReadRssi()

    expect(submission.rssi).toBeDefined()
    await expect(submission.rssi.wait(1_000)).resolves.toEqual({ rssi: -47 })
  })

  it('projects MTU query and request, forwarding the requested size', async () => {
    const generated = makeConnection()
    const connection = wrapConnection(generated)

    const queried = await connection.beginQueryMtu().mtu.wait(1_000)
    expect(queried.info).toEqual({
      mtu: 23,
      maximumWriteWithResponse: 20,
      maximumWriteWithoutResponse: 20,
    })

    const requested = connection.beginRequestMtu(185)
    expect(generated.beginRequestMtu).toHaveBeenCalledWith(185)
    await expect(requested.mtu.wait(1_000)).resolves.toEqual({
      info: {
        mtu: 247,
        maximumWriteWithResponse: 244,
        maximumWriteWithoutResponse: 244,
      },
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
      const submission = connection.beginSetConnectionPriority(name)
      expect(generated.beginSetConnectionPriority).toHaveBeenLastCalledWith(value)
      await expect(submission.priority.wait(1_000)).resolves.toEqual({})
    }
  })

  it('projects GATT cache refresh', async () => {
    const connection = wrapConnection(makeConnection())
    const submission = connection.beginGattCacheRefresh()

    expect(submission.refresh).toBeDefined()
    await expect(submission.refresh.wait(1_000)).resolves.toEqual({})
  })

  it('projects bond, bond progress and remove-bond', async () => {
    const generated = makeConnection()
    const connection = wrapConnection(generated)

    const bond = connection.beginBond('123456')
    expect(generated.beginCreateBond).toHaveBeenCalledWith('123456')
    await expect(bond.bond.wait(1_000)).resolves.toEqual({ state: 'bonded' })
    await expect(bond.bond.nextState(1_000)).resolves.toEqual({
      state: 'bonding',
      ended: false,
    })

    const remove = connection.beginRemoveBond()
    expect(generated.beginRemoveBond).toHaveBeenCalledTimes(1)
    await expect(remove.bond.wait(1_000)).resolves.toEqual({ state: 'none' })
  })

  it('projects bond refusals and failures', async () => {
    const refused = wrapConnection(
      makeConnection({
        beginCreateBond: jest.fn(() => {
          throw ffiError()
        }),
      }),
    )
    expect(refused.beginBond()).toEqual({ failure: FAILURE_INFO })

    const failed = wrapConnection(
      makeConnection({
        beginCreateBond: jest.fn(() => makeFailingOperation()),
      }),
    )
    await expect(failed.beginBond().bond.wait(1_000)).resolves.toEqual({
      failure: FAILURE_INFO,
    })
  })
})

describe('cancel receipts', () => {
  it('keeps every cancel answer as a receipt, not a failure', async () => {
    const operation = makeOperation()
    operation.cancel = jest.fn(async () => CANCEL_ALREADY_TERMINAL)
    const connection = wrapConnection(
      makeConnection({
        beginDisconnect: jest.fn(() => operation),
      }),
    )

    await expect(connection.beginDisconnect().disconnect.cancel()).resolves.toEqual({
      outcome: 'alreadyTerminal',
    })
  })

  it('projects a real cancel fault as a failure', async () => {
    const operation = makeOperation()
    operation.cancel = jest.fn(async () => {
      throw ffiError()
    })
    const connection = wrapConnection(
      makeConnection({
        beginDisconnect: jest.fn(() => operation),
      }),
    )

    await expect(connection.beginDisconnect().disconnect.cancel()).resolves.toEqual({
      failure: FAILURE_INFO,
    })
  })

  it('projects a GATT read cancel receipt', async () => {
    const read = makeOperation(new Uint8Array([1]).buffer)
    const session = {
      sameSession: () => true,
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
    const result = await wrapConnection(
      makeConnection({
        beginDiscoverGatt: jest.fn(() => makeOperation(session)),
      }),
    ).beginDiscoverGatt().discovery.wait(1_000)
    const characteristic = result.session.services()[0].characteristics()[0]

    await expect(characteristic.beginRead().read.cancel()).resolves.toEqual({
      outcome: 'requested',
    })
  })
})
