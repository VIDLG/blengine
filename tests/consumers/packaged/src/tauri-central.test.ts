// Runtime proof of `@blengine/tauri`'s unified `BlengCentral` surface against mocked Tauri IPC.
import {
  BLENG_ERROR_CODES,
  BlengOperationError,
  closeBlengCentral,
  createBlengCentral,
  failureReason,
  getBlengCentral,
  isBlengError,
  isBlengTimeout,
  run,
  shareLane,
  watchAdapter,
  watchEnd,
} from '@blengine/tauri'
import type { BlengAdapterEvent, BlengEnd, BlengScanEvent } from '@blengine/tauri'
import { invoke } from '@tauri-apps/api/core'

jest.mock('@tauri-apps/api/core', () => ({ invoke: jest.fn() }))

function toBase64(bytes: Uint8Array): string {
  return btoa(String.fromCharCode(...bytes))
}

describe('@blengine/tauri unified BlengCentral surface', () => {
  const ipc = jest.mocked(invoke)

  beforeEach(() => {
    ipc.mockReset()
  })

  it('runs the full scan -> connect -> GATT -> read/write/subscribe -> bond -> close flow', async () => {
    ipc.mockImplementation(async (command: string, rawArgs?: unknown) => {
      const args = rawArgs as Record<string, unknown> | undefined
      switch (command) {
        case 'plugin:bleng|initialize':
          return {
            platform: 'apple',
            contractVersion: 1,
            adapter: {
              state: 'poweredOn',
              scanAuthorization: 'authorized',
              connectionAuthorization: 'authorized',
              name: 'MacBLE',
            },
            adapterVersion: 3,
            scan: { kind: 'idle' },
            connections: [],
            subscriptions: [],
          }
        case 'plugin:bleng|begin_scan':
          return { operation: 10 }
        case 'plugin:bleng|wait_scan_started':
          return { session: 'scan-1' }
        case 'plugin:bleng|scan_next_batch':
          return [
            {
              kind: 'advertisement',
              peripheral: 'periph-1',
              rssi: -48,
              name: 'ViLight',
              services: ['0000180d-0000-1000-8000-00805f9b34fb'],
              manufacturerData: [{ companyId: 0x004c, payload: toBase64(new Uint8Array([1, 2])) }],
              serviceData: [],
              connectable: true,
            },
          ]
        case 'plugin:bleng|begin_scan_stop':
          return { operation: 11 }
        case 'plugin:bleng|begin_connect':
          return { operation: 12 }
        case 'plugin:bleng|wait_connect':
          return { connection: 'conn-1' }
        case 'plugin:bleng|begin_discover_gatt':
          return { operation: 13 }
        case 'plugin:bleng|begin_read_characteristic':
          return { operation: 14 }
        case 'plugin:bleng|begin_write_characteristic':
          return { operation: 15 }
        case 'plugin:bleng|begin_subscription':
          return { operation: 16 }
        case 'plugin:bleng|wait_subscription_enabled':
          return { subscription: 'sub-1', actualMode: 'notification' }
        case 'plugin:bleng|subscription_next_batch':
          return [
            {
              kind: 'value',
              connection: 'conn-1',
              session: 'gatt-1',
              subscription: 'sub-1',
              characteristic: 'ch-1',
              value: toBase64(new Uint8Array([0xaa, 0xbb])),
            },
          ]
        case 'plugin:bleng|begin_disable_subscription':
          return { operation: 17 }
        case 'plugin:bleng|begin_bond':
          return { operation: 18 }
        case 'plugin:bleng|bond_next':
          return { kind: 'state', state: 'bonding', ended: false }
        case 'plugin:bleng|connection_end':
          return { connection: 'conn-1', reason: 'requested', message: null, failure: null }
        case 'plugin:bleng|shutdown':
          return { scans: 0, connections: 0, subscriptions: 0 }
        case 'plugin:bleng|wait_operation': {
          const op = args?.operation
          if (op === 11 || op === 15 || op === 17) return null
          if (op === 13) {
            return {
              session: 'gatt-1',
              services: [
                {
                  id: 'svc-1',
                  uuid: '0000180d-0000-1000-8000-00805f9b34fb',
                  primary: true,
                  characteristics: [
                    {
                      id: 'ch-1',
                      uuid: '00002a37-0000-1000-8000-00805f9b34fb',
                      properties: {
                        readable: true,
                        writableWithResponse: true,
                        writableWithoutResponse: false,
                        notifiable: true,
                        indicatable: false,
                      },
                      descriptors: [],
                    },
                  ],
                },
              ],
            }
          }
          if (op === 14) return { value: toBase64(new Uint8Array([0x10, 0x20])) }
          if (op === 18) return { state: 'bonded' }
          throw new Error(`unexpected wait_operation ${String(op)}`)
        }
        default:
          throw new Error(`unexpected command ${command}`)
      }
    })

    const central = createBlengCentral()
    expect(central.isClosed).toBe(false)
    const snapshot = await central.initialize()
    expect(snapshot).toEqual({
      state: 'poweredOn',
      scanAuthorization: 'authorized',
      connectionAuthorization: 'authorized',
      name: 'MacBLE',
    })

    const scan = central.beginScan({
      manufacturerData: { companyId: 0x004c, data: new Uint8Array([1, 2]) },
    })
    await scan.waitUntilStarted(2_000)
    expect(scan.isScanning).toBe(true)

    const event: BlengScanEvent = await scan.nextEvent(2_000)
    expect(event.kind).toBe('advertisement')
    if (event.kind !== 'advertisement') throw new Error('expected advertisement')
    expect(event.advertisement.localName).toBe('ViLight')
    expect(event.advertisement.peripheral.samePeripheral(event.advertisement.peripheral)).toBe(true)
    await run(scan.beginStop(), { timeoutMs: 2_000 })

    const connection = await run(event.advertisement.peripheral.beginConnect(), { timeoutMs: 5_000 })
    expect(connection.isConnected).toBe(true)
    expect(connection.localName).toBe('ViLight')

    const session = await run(connection.beginDiscoverGatt(), { timeoutMs: 5_000 })
    expect(session.services).toHaveLength(1)
    expect(session.services[0].kind).toBe('primary')
    const ch = session.services[0].characteristics[0]

    const readBytes = await run(ch.beginRead(), { timeoutMs: 5_000 })
    expect(Array.from(readBytes)).toEqual([0x10, 0x20])
    await run(ch.beginWrite(new Uint8Array([0x01]), 'withResponse'), { timeoutMs: 5_000 })

    const sub = ch.beginSubscription('requireNotification')
    expect(await sub.waitUntilEnabled(2_000)).toBe('notification')
    const subEvent = await sub.nextEvent(2_000)
    expect(subEvent).toEqual({ kind: 'value', value: new Uint8Array([0xaa, 0xbb]) })
    await run(sub.beginDisable(), { timeoutMs: 2_000 })

    const bond = connection.beginBond()
    expect(await bond.nextState(2_000)).toEqual({ kind: 'state', state: 'bonding', ended: false })
    expect(await run(bond, { timeoutMs: 2_000 })).toBe('bonded')

    const endedPromise = new Promise<BlengEnd>((resolve) => {
      watchEnd(connection, resolve)
    })
    expect(await endedPromise).toEqual({ reason: 'requested' })

    await central.close()
    expect(central.isClosed).toBe(true)
  })

  it('unifies BlengOperationError, BLENG_ERROR_CODES, failureReason, watchAdapter, and shareLane', async () => {
    const err = new BlengOperationError({
      domain: 'operation',
      code: BLENG_ERROR_CODES.TIMEOUT,
      message: 'timed out',
    })
    expect(err).toBeInstanceOf(BlengOperationError)
    expect(isBlengError(err)).toBe(true)
    expect(isBlengTimeout(err)).toBe(true)
    expect(err.code).toBe(BLENG_ERROR_CODES.TIMEOUT)
    expect(err.reason).toBe(failureReason(err))
    expect(err.reason).toBe('The operation timed out.')

    ipc
      .mockResolvedValueOnce({
        platform: 'apple',
        contractVersion: 1,
        adapter: {
          state: 'poweredOn',
          scanAuthorization: 'authorized',
          connectionAuthorization: 'authorized',
          name: null,
        },
        adapterVersion: 1,
        scan: { kind: 'idle' },
        connections: [],
        subscriptions: [],
      })
      .mockResolvedValueOnce({
        version: 2,
        adapter: {
          state: 'poweredOff',
          scanAuthorization: 'authorized',
          connectionAuthorization: 'authorized',
          name: null,
        },
      })
      .mockResolvedValueOnce({ scans: 0, connections: 0, subscriptions: 0 })

    const singleton = getBlengCentral()
    expect(getBlengCentral()).toBe(singleton)
    await singleton.initialize()

    const events: BlengAdapterEvent[] = []
    const observed = new Promise<void>((resolve) => {
      const stop = watchAdapter(singleton, (ev) => {
        events.push(ev)
        stop()
        resolve()
      })
    })
    await observed
    expect(events[0]).toEqual({
      kind: 'snapshot',
      snapshot: {
        state: 'poweredOff',
        scanAuthorization: 'authorized',
        connectionAuthorization: 'authorized',
      },
    })

    let idx = 0
    const shared = shareLane<{ kind: 'value'; n: number } | { kind: 'ended' }>({
      async nextEvent() {
        return idx++ === 0 ? { kind: 'value', n: 42 } : { kind: 'ended' }
      },
    })
    const seen: Array<{ kind: string; n?: number }> = []
    await new Promise<void>((resolve) => {
      shared.subscribe((ev) => {
        seen.push(ev)
        if (ev.kind === 'ended') resolve()
      })
    })
    expect(seen).toEqual([{ kind: 'value', n: 42 }, { kind: 'ended' }])
    shared.close()

    await closeBlengCentral()
    expect(singleton.isClosed).toBe(true)
  })

  it('supports Symbol.asyncDispose on central and Symbol.dispose on pull lanes', async () => {
    ipc.mockImplementation(async (command: string) => {
      switch (command) {
        case 'plugin:bleng|initialize':
          return {
            platform: 'apple',
            contractVersion: 1,
            adapter: {
              state: 'poweredOn',
              scanAuthorization: 'authorized',
              connectionAuthorization: 'authorized',
              name: null,
            },
            adapterVersion: 1,
            scan: { kind: 'idle' },
            connections: [],
            subscriptions: [],
          }
        case 'plugin:bleng|begin_scan':
          return { operation: 21 }
        case 'plugin:bleng|wait_scan_started':
          return { session: 'scan-21' }
        case 'plugin:bleng|detach_scan':
          return undefined
        case 'plugin:bleng|shutdown':
          return { scans: 0, connections: 0, subscriptions: 0 }
        default:
          throw new Error(`unexpected command ${command}`)
      }
    })

    const central = createBlengCentral()
    await central.initialize()
    const scan = central.beginScan()
    await scan.waitUntilStarted(2_000)
    if (typeof Symbol.dispose === 'symbol') {
      scan[Symbol.dispose]()
    } else {
      scan.detach()
    }
    expect(scan.isScanning).toBe(false)
    if (typeof Symbol.asyncDispose === 'symbol') {
      await central[Symbol.asyncDispose]()
    } else {
      await central.close()
    }
    expect(central.isClosed).toBe(true)
  })

  it('handles idempotent initialize, ACL bridge errors, owner retirement, overflow, and sync validation', async () => {
    let initCalls = 0
    ipc.mockImplementation(async (command: string) => {
      switch (command) {
        case 'plugin:bleng|initialize':
          initCalls += 1
          return {
            platform: 'apple',
            contractVersion: 1,
            adapter: {
              state: 'poweredOn',
              scanAuthorization: 'authorized',
              connectionAuthorization: 'authorized',
              name: null,
            },
            adapterVersion: 1,
            scan: { kind: 'idle' },
            connections: [],
            subscriptions: [],
          }
        case 'plugin:bleng|begin_scan':
          return { operation: 31 }
        case 'plugin:bleng|wait_scan_started':
          return { session: 'scan-31' }
        case 'plugin:bleng|scan_next_batch':
          throw {
            domain: 'delivery',
            code: 'delivery.advertisement_overflow',
            message: 'overflow',
          }
        case 'plugin:bleng|begin_device_query':
          return { operation: 32 }
        case 'plugin:bleng|wait_operation':
          return [{ key: 'comp-1', connected: false, bonded: true }]
        case 'plugin:bleng|adapter_next':
          return new Promise(() => {})
        case 'plugin:bleng|shutdown':
          throw 'bleng.shutdown not allowed by ACL'
        default:
          throw new Error(`unexpected command ${command}`)
      }
    })

    const central = createBlengCentral()
    const [a, b] = await Promise.all([central.initialize(), central.initialize()])
    expect(a.state).toBe('poweredOn')
    expect(b.state).toBe('poweredOn')
    expect((await central.initialize()).state).toBe('poweredOn')
    expect(initCalls).toBe(1)

    const companionDevices = await run(central.beginDeviceQuery('companion'), { timeoutMs: 2_000 })
    expect(companionDevices).toEqual([{ key: 'comp-1', connected: false, bonded: true }])

    const scan = central.beginScan()
    await scan.waitUntilStarted(2_000)
    expect(await scan.nextEvent(2_000)).toEqual({
      kind: 'ended',
      ended: { reason: 'overflowed' },
    })

    // Detaching an adapter observation wakes a parked adapter_next pull immediately.
    const obs = central.beginAdapterObservation()
    const parked = obs.nextEvent(30_000)
    obs.detach()
    expect(await parked).toEqual({
      kind: 'ended',
      ended: { reason: 'detached' },
    })

    // Invalid scan options throw synchronously with BlengOperationError.
    expect(() => central.beginScan(null as never)).toThrow(BlengOperationError)
    expect(() => central.beginDeviceQuery('invalid' as never)).toThrow(BlengOperationError)

    // Raw Tauri ACL rejection is wrapped into BlengOperationError(bridge_failure) and retained across retries.
    await expect(central.close()).rejects.toMatchObject({
      name: 'BlengOperationError',
      code: BLENG_ERROR_CODES.BRIDGE_FAILURE,
    })
    await expect(central.close()).rejects.toMatchObject({
      code: BLENG_ERROR_CODES.BRIDGE_FAILURE,
    })
  })
})
