import React from 'react'
import { act, fireEvent, render, screen, userEvent } from '@testing-library/react-native'
import { BlengOperationError, createBlengCentral } from '@blengine/react-native-bleng'
import { CCCD_UUID } from '@blengine/scene-contract'
import type {
  BlengAdapterSnapshot, BlengCancelOutcome, BlengCharacteristicProperties, BlengConnection,
  BlengFailureInfo, BlengGattCharacteristic, BlengGattDescriptor, BlengGattService,
  BlengGattSession, BlengOperation, BlengPeripheral, BlengScan, BlengScanAdvertisement,
  BlengScanEvent, BlengCentral,
} from '@blengine/react-native-bleng'
import App from './App'
import { mockGattSession } from './mockGattSession'

jest.mock('@blengine/react-native-bleng', () => ({
  ...jest.requireActual('@blengine/react-native-bleng'),
  createBlengCentral: jest.fn(),
}))
const createCentral = jest.mocked(createBlengCentral)
afterEach(() => { closeTrace.mockRestore() })

const snapshot: BlengAdapterSnapshot = {
  state: 'poweredOn', scanAuthorization: 'authorized', connectionAuthorization: 'authorized',
}
const TARGET = '00002a37-0000-1000-8000-00805f9b34fb'


function properties(flags: Partial<BlengCharacteristicProperties>): BlengCharacteristicProperties {
  return {
    readable: false, writableWithResponse: false, writableWithoutResponse: false,
    notifiable: false, indicatable: false, ...flags,
  }
}

function descriptorFixture(uuid = CCCD_UUID) {
  const readWait = jest.fn<Promise<Uint8Array>, [number?]>()
  const writeWait = jest.fn<Promise<void>, [number?]>()
  const beginWrite = jest.fn()
  const descriptor = {
    uuid,
    beginRead: () => ({ wait: readWait, cancel: jest.fn() } as unknown as BlengOperation<Uint8Array>),
    beginWrite: (value: Uint8Array) => {
      // A platform may refuse the submission before anything is queued (CoreBluetooth refuses
      // a direct CCCD write), so the fixture lets a test throw that refusal itself.
      return beginWrite(value)
        ?? ({ wait: writeWait, cancel: jest.fn() } as unknown as BlengOperation<void>)
    },
  } as unknown as BlengGattDescriptor
  return { descriptor, readWait, writeWait, beginWrite }
}

function fixture() {
  const beginDiscoverGatt = jest.fn()
  const discoveryWait = jest.fn<Promise<BlengGattSession>, [number?]>()
  const beginConnect = jest.fn()
  const peripheral = { beginConnect } as unknown as BlengPeripheral
  const scan = {
    waitUntilStarted: jest.fn<Promise<void>, [number?]>().mockResolvedValue(undefined),
    cancelStart: jest.fn<Promise<BlengCancelOutcome>, []>().mockResolvedValue('requested'),
    nextEvent: jest.fn<Promise<BlengScanEvent>, [number?]>().mockResolvedValue({
      kind: 'advertisement',
      advertisement: {
        peripheral, localName: 'cccd-target', advertisedServices: [], manufacturerData: [],
        serviceData: [], connectable: true,
      } as BlengScanAdvertisement,
    }),
    beginStop: jest.fn().mockReturnValue({ wait: jest.fn(), cancel: jest.fn() }),
    detach: jest.fn(),
  }
  const central = {
    isClosed: false,
    initialize: jest.fn().mockResolvedValue(snapshot),
    close: jest.fn().mockResolvedValue(undefined),
    beginScan: jest.fn().mockReturnValue(scan as unknown as BlengScan),
  }
  return { central, beginConnect, beginDiscoverGatt, discoveryWait }
}

let current: ReturnType<typeof fixture>
let closeTrace: jest.SpyInstance
beforeEach(() => {
  jest.clearAllMocks()
  closeTrace = jest.spyOn(console, 'info').mockImplementation(() => {})
  current = fixture()
  createCentral.mockReturnValue(current.central as unknown as BlengCentral)
})

async function press(id: string) {
  await userEvent.press(screen.getByTestId(id))
}

const fact = (key: string): string | null => {
  const text = screen.getByTestId('run-status').props.children as string
  const field = text.split(';').find(item => item.startsWith(`${key}=`))
  return field === undefined ? null : field.slice(key.length + 1)
}

/** Links, discovers and declares the target; `descriptors` is what the peer exposes. */
async function linked(descriptors: BlengGattDescriptor[]) {
  render(<App />)
  await press('start-session')
  await press('workbench-current')
  await press('start-scan')
  await press('next-scan-event')
  const connection = {
    beginDisconnect: jest.fn(),
    beginDiscoverGatt: current.beginDiscoverGatt,
    beginReadRssi: jest.fn(),
    awaitEnd: jest.fn(() => new Promise(() => {})),
  } as unknown as BlengConnection
  current.beginConnect.mockReturnValue({
    wait: jest.fn().mockResolvedValue(connection),
    cancel: jest.fn().mockResolvedValue('requested'),
  } as unknown as BlengOperation<BlengConnection>)
  await press('connect-peripheral')
  const service = {
    uuid: '0000180d-0000-1000-8000-00805f9b34fb',
    kind: 'primary',
    characteristics: [{
      uuid: TARGET, properties: properties({ notifiable: true }),
      descriptors,
      beginRead: jest.fn(), beginWrite: jest.fn(), beginSubscription: jest.fn(),
    } as unknown as BlengGattCharacteristic],
  } as unknown as BlengGattService
  const session = mockGattSession([service])
  current.beginDiscoverGatt.mockReturnValue({
    wait: current.discoveryWait, cancel: jest.fn().mockResolvedValue('requested'),
  } as unknown as BlengOperation<BlengGattSession>)
  current.discoveryWait.mockResolvedValue(session)
  await press('discover-gatt')
  fireEvent.changeText(screen.getByTestId('gatt-target'), TARGET)
}

it('reads the peer\u2019s own CCCD value as a separate fact', async () => {
  const cccd = descriptorFixture()
  await linked([cccd.descriptor])
  expect(fact('descriptor')).toBe('none')
  cccd.readWait.mockResolvedValue(new Uint8Array([0x00, 0x00]))
  await press('descriptor-read')
  expect(fact('descriptor')).toBe('done')
  expect(fact('descriptorValue')).toBe('0000')
  await press('workbench-evidence')
  expect(screen.getByTestId('lifecycle-evidence')).toHaveTextContent(/descriptor-read: succeeded/)
})

it('counts settled reads, so a same-value re-read is still a new fact', async () => {
  // The scene's `advance` guard depends on this: the App keeps showing the previous value, so
  // only the counter can prove that a second read of the *same* bytes actually happened.
  const cccd = descriptorFixture()
  await linked([cccd.descriptor])
  expect(fact('descriptorReadTotal')).toBe('0')
  cccd.readWait.mockResolvedValue(new Uint8Array([0x00, 0x00]))
  await press('descriptor-read')
  expect(fact('descriptorValue')).toBe('0000')
  expect(fact('descriptorReadTotal')).toBe('1')
  await press('descriptor-read')
  // Same bytes, a genuinely newer read.
  expect(fact('descriptorValue')).toBe('0000')
  expect(fact('descriptorReadTotal')).toBe('2')
})

it('says the descriptor is absent instead of inventing a read', async () => {
  // A characteristic with no CCCD cannot carry a subscription; that is a topology fact.
  await linked([])
  await press('descriptor-read')
  expect(fact('descriptor')).toBe('absent')
  expect(fact('descriptorValue')).toBe('none')
  expect(screen.getByTestId('descriptor-write')).toBeDisabled()
})

it('writes back exactly the bytes the peer reported, and only after a read', async () => {
  const cccd = descriptorFixture()
  await linked([cccd.descriptor])
  // Nothing was read yet, so there is nothing honest to write.
  expect(screen.getByTestId('descriptor-write')).toBeDisabled()
  cccd.readWait.mockResolvedValue(new Uint8Array([0x01, 0x00]))
  await press('descriptor-read')
  expect(fact('descriptorValue')).toBe('0100')
  cccd.writeWait.mockResolvedValue(undefined)
  await press('descriptor-write')
  expect(fact('descriptorWrite')).toBe('done')
  expect(cccd.beginWrite).toHaveBeenCalledTimes(1)
  expect(Array.from(cccd.beginWrite.mock.calls[0][0] as Uint8Array))
    .toEqual([0x01, 0x00])
})

it('reads the Events user description and writes Changed as UTF-8', async () => {
  const cud = descriptorFixture('2901')
  await linked([descriptorFixture().descriptor, cud.descriptor])
  fireEvent.changeText(screen.getByTestId('descriptor-target'), cud.descriptor.uuid)
  cud.readWait.mockResolvedValue(new TextEncoder().encode('Events'))
  await press('descriptor-read')
  expect(fact('descriptorValue')).toBe('4576656e7473')
  fireEvent.changeText(screen.getByTestId('gatt-write-value'), 'Changed')
  cud.writeWait.mockResolvedValue(undefined)
  await press('descriptor-write')
  expect(fact('descriptorWrite')).toBe('done')
  expect(cud.beginWrite).toHaveBeenCalledTimes(1)
  cud.readWait.mockResolvedValue(cud.beginWrite.mock.calls[0][0])
  await press('descriptor-read')
  expect(fact('descriptorValue')).toBe('4368616e676564')
})

it('settles the old descriptor read without lending its bytes to the new CCCD', async () => {
  const cccd = descriptorFixture()
  const cud = descriptorFixture('2901')
  await linked([cccd.descriptor, cud.descriptor])
  fireEvent.changeText(screen.getByTestId('descriptor-target'), cud.descriptor.uuid)
  let finish!: (bytes: Uint8Array) => void
  cud.readWait.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
  await press('descriptor-read')
  fireEvent.changeText(screen.getByTestId('descriptor-target'), CCCD_UUID)
  expect(screen.getByTestId('descriptor-read')).toBeDisabled()
  await act(async () => { finish(new Uint8Array([0x41, 0x42])) })
  expect(screen.getByTestId('action-ledger')).toHaveTextContent(/descriptor-read-wait\|succeeded/)
  expect(fact('descriptorReadTotal')).toBe('0')
  expect(fact('descriptor')).toBe('none')
  expect(fact('descriptorValue')).toBe('none')
  expect(screen.getByTestId('descriptor-write')).toBeDisabled()
  await press('descriptor-write')
  expect(cccd.beginWrite).not.toHaveBeenCalled()
  cccd.readWait.mockResolvedValue(new Uint8Array([1, 0]))
  await press('descriptor-read')
  await press('descriptor-write')
  expect(cccd.beginWrite).toHaveBeenCalledWith(new Uint8Array([1, 0]))
})

it.each([
  ['gatt-target', '', TARGET],
  ['descriptor-target', '2901', CCCD_UUID],
])('fences a descriptor read across %s A → B → A', async (field, other, original) => {
  const cccd = descriptorFixture()
  await linked([cccd.descriptor])
  let finish!: (bytes: Uint8Array) => void
  cccd.readWait.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
  await press('descriptor-read')
  await act(async () => {
    fireEvent.changeText(screen.getByTestId(field), other)
    fireEvent.changeText(screen.getByTestId(field), original)
  })
  await act(async () => { finish(new Uint8Array([1, 0])) })
  expect(screen.getByTestId(field).props.value).toBe(original)
  expect(screen.getByTestId('action-ledger')).toHaveTextContent(/descriptor-read-wait\|succeeded/)
  expect(fact('descriptor')).toBe('none')
  expect(fact('descriptorValue')).toBe('none')
  expect(screen.getByTestId('descriptor-write')).toBeDisabled()
  expect(screen.getByTestId('descriptor-read')).toBeEnabled()
})

it('keeps a late write failure in the ledger only after changing the characteristic', async () => {
  const cccd = descriptorFixture()
  await linked([cccd.descriptor])
  cccd.readWait.mockResolvedValue(new Uint8Array([1, 0]))
  await press('descriptor-read')
  cccd.writeWait.mockResolvedValueOnce(undefined)
  await press('descriptor-write')
  let fail!: (error: Error) => void
  cccd.writeWait.mockReturnValueOnce(new Promise((_, reject) => { fail = reject }))
  await press('descriptor-write')
  fireEvent.changeText(screen.getByTestId('gatt-target'), '')
  fireEvent.changeText(screen.getByTestId('gatt-target'), TARGET)
  await act(async () => { fail(new Error('old write')) })
  expect(screen.getByTestId('action-ledger')).toHaveTextContent(/descriptor-write-wait\|failed\|old write/)
  expect(fact('descriptor')).toBe('none')
  expect(fact('descriptorWrite')).toBe('none')
  expect(fact('failure')).toBe('none')
  expect(screen.getByTestId('descriptor-read')).toBeEnabled()
})

it('reports a refused descriptor read as failed, not as absent', async () => {
  const cccd = descriptorFixture()
  await linked([cccd.descriptor])
  cccd.readWait.mockRejectedValue(new Error('Bleng operation timed out'))
  await press('descriptor-read')
  expect(fact('descriptor')).toBe('failed')
  // A failed read still settled: the counter advances so a scene is not stuck waiting for it.
  expect(fact('descriptorReadTotal')).toBe('1')
  expect(fact('failure')).not.toBe('none')
})

it('reports a platform that refuses the write as itself, not as a failed write', async () => {
  // CoreBluetooth refuses a direct CCCD write (it demands setNotifyValue), so the package
  // answers with its typed not_supported code. That is a platform answer: the App must say
  // `unsupported` rather than blur it into `failed`, and the bytes it read stay on screen.
  const cccd = descriptorFixture()
  await linked([cccd.descriptor])
  cccd.readWait.mockResolvedValue(new Uint8Array([0x00, 0x00]))
  await press('descriptor-read')
  expect(fact('descriptorValue')).toBe('0000')
  cccd.beginWrite.mockImplementation(() => {
    throw new BlengOperationError({
      domain: 'submission',
      code: 'bleng.dispatch_rejected.not_supported',
      message: 'CoreBluetooth configures a CCCD through setNotifyValue(_:for:)',
    } as BlengFailureInfo)
  })
  await press('descriptor-write')
  expect(fact('descriptorWrite')).toBe('unsupported')
  expect(fact('failure')).toBe('submission/bleng.dispatch_rejected.not_supported')
  // The peer's value is unchanged because nothing was written.
  expect(fact('descriptorValue')).toBe('0000')
})
