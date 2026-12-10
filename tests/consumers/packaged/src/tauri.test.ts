// The *packed* Tauri guest package, loaded as a downstream window would load it: identity
// constants, the command list and the failure guard must be there, and the wire types must still be
// reachable through `@blengine/bleng-core` (which the install resolved from `dist/`).
import {
  BlengError,
  COMMANDS,
  DEFAULT_OPERATION_TIMEOUT_MS,
  PLUGIN_NAME,
  adapterNext,
  isBlengError,
  isBlengTimeout,
  isFailure,
  isIdle,
  run,
} from '@blengine/tauri-bleng'
import type { Capability, Failure, ScanFiltersInput } from '@blengine/tauri-bleng'

it('pins the plugin identity a window and its ACL both use', () => {
  expect(PLUGIN_NAME).toBe('bleng')
  expect(DEFAULT_OPERATION_TIMEOUT_MS).toBe(10_000)
})

it('exposes the command list without duplicates', () => {
  expect(COMMANDS.length).toBeGreaterThan(20)
  expect(new Set(COMMANDS).size).toBe(COMMANDS.length)
})

it('exposes the adapter cursor a window reads instead of a push channel', () => {
  expect(typeof adapterNext).toBe('function')
})

it('narrows a failure by its stable domain and code', () => {
  const failure: Failure = { domain: 'delivery', code: 'delivery.pull_busy', message: 'busy' }
  expect(isFailure(failure)).toBe(true)
  expect(isFailure({ code: 'delivery.pull_busy' })).toBe(false)
  expect(isIdle({ domain: 'operation', code: 'bleng.timeout', message: 'idle' })).toBe(true)
  expect(isBlengTimeout({ domain: 'operation', code: 'bleng.timeout', message: 'idle' })).toBe(true)
  expect(isIdle({ domain: 'operation', code: 'operation.timeout', message: 'not idle' })).toBe(
    false,
  )
})

it('wraps failures in BlengError extending Error and supports run() with AbortSignal', async () => {
  const err = new BlengError({ domain: 'operation', code: 'bleng.timeout', message: 'timed out' })
  expect(err).toBeInstanceOf(Error)
  expect(err).toBeInstanceOf(BlengError)
  expect(err.isTimeout).toBe(true)
  expect(isBlengError(err)).toBe(true)
  expect(isBlengTimeout(err)).toBe(true)
  expect(isFailure(err)).toBe(true)
  expect(isIdle(err)).toBe(true)

  let cancelled = false
  const controller = new AbortController()
  const cap: Capability<string> = {
    operation: 1,
    wait: async () => {
      controller.abort()
      return 'ok'
    },
    cancel: async () => {
      cancelled = true
      return 'requested'
    },
  }
  await expect(run(cap, { signal: controller.signal })).resolves.toBe('ok')
  expect(cancelled).toBe(true)
})

it('keeps the caller-side filter shape importable', () => {
  const filters: ScanFiltersInput = { serviceUuids: [], allowDuplicates: false }
  expect(filters.serviceUuids).toEqual([])
})
