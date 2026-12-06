// The public factory is the ubrn facade on every platform now. Construction must stay synchronous
// and native-free: the owner (and its JSI install) is assembled by `initialize()`, so a facade that
// has not started answers the lifecycle failure arm instead of throwing or touching native state.
import { createBlengCentral } from '@blengine/react-native-bleng'

const scanOptions = { serviceUuids: [] } as never

it('builds the facade without assembling a native owner', () => {
  const central = createBlengCentral()

  expect(central.name).toBe('BlengCentral')
  expect(String(central)).toBe('BlengCentral')
  expect(central.equals(central)).toBe(true)
})

it('answers the lifecycle failure arm before initialize() instead of throwing', () => {
  const central = createBlengCentral()

  const submission = central.beginScan(scanOptions)
  expect('failure' in submission).toBe(true)
  if ('failure' in submission) {
    expect(submission.failure.domain).toBe('lifecycle')
    expect(submission.failure.code).toBe('owner_uninitialized')
  }
})

it('stays closed after close() even when it never assembled an owner', async () => {
  const central = createBlengCentral()

  expect(await central.close()).toEqual({ closed: true })

  const submission = central.beginScan(scanOptions)
  expect('failure' in submission).toBe(true)
  if ('failure' in submission) {
    expect(submission.failure.code).toBe('owner_closed')
  }
})
