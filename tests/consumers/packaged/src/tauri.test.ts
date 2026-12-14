// The *packed* Tauri guest package, loaded as a downstream window would load it: identity
// constants, the command list and the failure guard must be there, and the wire types must still be
// reachable through `@blengine/bleng-core` (which the install resolved from `dist/`).
import {
  BlengError,
  COMMANDS,
  DEFAULT_OPERATION_TIMEOUT_MS,
  PLUGIN_NAME,
  adapterNext,
  beginCompanionPresence,
  companionPresenceNext,
  detachCompanionPresence,
  isBlengError,
  isBlengTimeout,
  isFailure,
  isIdle,
  run,
} from '@blengine/tauri-bleng'
import type { Capability, Failure, ScanFiltersInput } from '@blengine/tauri-bleng'

import { invoke } from "@tauri-apps/api/core"

jest.mock("@tauri-apps/api/core", () => ({ invoke: jest.fn() }))

it("wraps serialized IPC failures but preserves existing errors", async () => {
  const failure = {
    domain: "observation",
    code: "bleng.timeout",
    message: "idle",
    platform: { platform: "android", status: 8 },
  }
  const original = new BlengError({ domain: "delivery", code: "delivery.pull_busy", message: "busy" })
  const transport = new Error("IPC unavailable")
  jest.mocked(invoke)
    .mockRejectedValueOnce(failure)
    .mockRejectedValueOnce(original)
    .mockRejectedValueOnce(transport)
  const pending = adapterNext(0, 10)
  await expect(pending).rejects.toBeInstanceOf(BlengError)
  await expect(pending).rejects.toMatchObject({ ...failure, isTimeout: true })
  await expect(adapterNext(0, 10)).rejects.toBe(original)
  await expect(adapterNext(0, 10)).rejects.toBe(transport)
})

// Model the host's monotonic lane ids independently of test order.
let presenceId = 0
const nextPresenceId = () => String(++presenceId)

it("binds even late iterator cleanup to the original companion lane", async () => {
  const firstId = nextPresenceId()
  const secondId = nextPresenceId()
  const ipc = jest.mocked(invoke).mockReset()
  ipc.mockResolvedValueOnce(firstId).mockResolvedValueOnce({ present: true, key: "1" })
    .mockResolvedValueOnce(secondId)
  const first = await beginCompanionPresence()
  const iterator = first.events({ timeoutMs: 10 })[Symbol.asyncIterator]()
  await iterator.next()
  const second = await beginCompanionPresence()
  await iterator.return!()
  await second.nextEvent(20)
  expect(ipc.mock.calls[1]).toEqual(["plugin:bleng|companion_presence_next", { lane: firstId, timeoutMs: 10 }])
  expect(ipc.mock.calls[3]).toEqual(["plugin:bleng|detach_companion_presence", { lane: firstId }])
  expect(ipc.mock.calls[4]).toEqual(["plugin:bleng|companion_presence_next", { lane: secondId, timeoutMs: 20 }])
  await companionPresenceNext(30)
  await detachCompanionPresence()
  expect(ipc.mock.calls[5]).toEqual(["plugin:bleng|companion_presence_next", { timeoutMs: 30 }])
  expect(ipc.mock.calls[6]).toEqual(["plugin:bleng|detach_companion_presence", {}])
})

it('discards a companion reply after confirmed detach', async () => {
  let finish!: (value: unknown) => void
  const ipc = jest.mocked(invoke).mockReset().mockResolvedValueOnce(nextPresenceId())
    .mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
    .mockResolvedValueOnce(undefined)
  const lane = await beginCompanionPresence()
  const pending = lane.nextEvent(10)
  await expect(companionPresenceNext(20)).rejects.toMatchObject({ code: 'delivery.pull_busy' })
  await lane.detach()
  finish({ present: true, key: '1' })
  await expect(pending).rejects.toMatchObject({ code: 'delivery.detached' })
  expect(ipc).toHaveBeenCalledTimes(3)
})

it('keeps the newest host generation when companion begins resolve out of order', async () => {
  let finishPull!: (value: unknown) => void
  let finishBegin!: (value: unknown) => void
  const event = { present: true, key: '1' }
  const oldId = nextPresenceId()
  const slowId = nextPresenceId()
  const ipc = jest.mocked(invoke).mockReset().mockResolvedValueOnce(oldId)
    .mockReturnValueOnce(new Promise((resolve) => { finishPull = resolve }))
    .mockReturnValueOnce(new Promise((resolve) => { finishBegin = resolve }))
    .mockResolvedValueOnce(nextPresenceId())
    .mockResolvedValueOnce(event)
  const old = await beginCompanionPresence()
  const pending = old.events()[Symbol.asyncIterator]().next()
  const slow = beginCompanionPresence()
  const current = await beginCompanionPresence()
  finishBegin(slowId)
  const stale = await slow
  finishPull(event)
  await expect(pending).resolves.toMatchObject({ done: true })
  await expect(stale.nextEvent()).rejects.toMatchObject({ code: 'delivery.detached' })
  await expect(current.nextEvent()).resolves.toEqual(event)
  expect(ipc).toHaveBeenCalledTimes(5)
})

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
