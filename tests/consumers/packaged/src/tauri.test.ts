// The *packed* Tauri guest package, loaded as a downstream window would load it: identity
// constants, the command list and the failure guard must be there, and the wire types must still be
// reachable through `@blengine/bleng-protocol` (which the install resolved from `dist/`).
import { COMMANDS, PLUGIN_NAME, adapterNext, isFailure, isIdle } from '@blengine/tauri-bleng'
import type { Failure, ScanFiltersInput } from '@blengine/tauri-bleng'

it('pins the plugin identity a window and its ACL both use', () => {
  expect(PLUGIN_NAME).toBe('bleng')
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
  expect(isIdle({ domain: 'operation', code: 'operation.timeout', message: 'not idle' })).toBe(
    false,
  )
})

it('keeps the caller-side filter shape importable', () => {
  const filters: ScanFiltersInput = { service_uuids: [], allow_duplicates: false }
  expect(filters.service_uuids).toEqual([])
})
