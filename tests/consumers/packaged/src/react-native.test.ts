// Behavior of the *packed* React Native package, not of its source checkout: this file imports
// `@blengine/react-native-bleng`, which resolves to the installed tarball. A missing file, a
// hand-edited barrel or a dependency the tarball forgot shows up here, where `tsc` alone would
// still be happy.
import {
  BlengOperationError,
  failureReason,
  isBlengError,
  isBlengTimeout,
  run,
  shareLane,
} from '@blengine/react-native-bleng'
import type { BlengFailureInfo } from '@blengine/react-native-bleng'

function failure(code: string, message = 'native display text'): BlengFailureInfo {
  return { domain: 'delivery', code, message }
}

it('maps the stable code suffix instead of the native message', () => {
  expect(failureReason(failure('delivery.byte_overflow'))).toBe(
    'The bounded byte buffer overflowed and ended the lane.',
  )
  expect(failureReason(failure('delivery.pull_busy'))).toBe(
    'Another pull is already pending on this lane.',
  )
})

it('falls back to the native message for an unknown code', () => {
  expect(failureReason(failure('delivery.something_new'))).toBe('native display text')
})

it('narrows BlengOperationError and bleng.timeout', () => {
  const busy = new BlengOperationError(failure('delivery.pull_busy'))
  const timeout = new BlengOperationError(failure('bleng.timeout'))
  expect(isBlengError(busy)).toBe(true)
  expect(isBlengTimeout(busy)).toBe(false)
  expect(isBlengTimeout(timeout)).toBe(true)
  expect(isBlengError(null)).toBe(false)
  expect(isBlengError(new Error('other'))).toBe(false)
})

it('exposes the unified operation and lane helpers', () => {
  expect(typeof run).toBe('function')
  expect(typeof shareLane).toBe('function')
})
