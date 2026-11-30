// Behavior of the *packed* React Native package, not of its source checkout: this file imports
// `@blengine/react-native-bleng`, which resolves to the installed tarball. A missing file, a
// hand-edited barrel or a dependency the tarball forgot shows up here, where `tsc` alone would
// still be happy.
import {
  failureReason,
  isBlengFailure,
  pendingOperation,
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

it('narrows a native failure shape', () => {
  expect(isBlengFailure({ failure: failure('delivery.pull_busy') })).toBe(true)
  expect(isBlengFailure(null)).toBe(false)
  expect(isBlengFailure({ failure: { code: 7 } })).toBe(false)
})

it('exposes the pending-operation helpers a window programs against', () => {
  expect(typeof pendingOperation).toBe('function')
  expect(typeof shareLane).toBe('function')
})
