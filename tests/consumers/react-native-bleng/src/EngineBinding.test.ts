// The public factory is the ubrn facade on every platform now. Construction must stay synchronous
// and native-free: the owner (and its JSI install) is assembled by `initialize()`, so a facade that
// has not started throws `BlengOperationError` with `owner_uninitialized` without touching native state.
import { BlengOperationError, createBlengCentral } from '@blengine/react-native-bleng'

const scanOptions = { serviceUuids: [] } as never

it('builds the facade without assembling a native owner', () => {
  const central = createBlengCentral()

  expect(central.isClosed).toBe(false)
})

it('throws lifecycle owner_uninitialized before initialize()', () => {
  const central = createBlengCentral()

  let caught: unknown
  try {
    central.beginScan(scanOptions)
  } catch (error) {
    caught = error
  }
  expect(caught).toBeInstanceOf(BlengOperationError)
  expect((caught as BlengOperationError).domain).toBe('lifecycle')
  expect((caught as BlengOperationError).code).toBe('owner_uninitialized')
})

it('stays closed after close() even when it never assembled an owner', async () => {
  const central = createBlengCentral()

  await expect(central.close()).resolves.toBeUndefined()
  expect(central.isClosed).toBe(true)

  let caught: unknown
  try {
    central.beginScan(scanOptions)
  } catch (error) {
    caught = error
  }
  expect(caught).toBeInstanceOf(BlengOperationError)
  expect((caught as BlengOperationError).code).toBe('central.closed')
})
