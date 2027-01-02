import { invoke } from '@tauri-apps/api/core'
import {
  BlengError,
  DEFAULT_OPERATION_TIMEOUT_MS,
  beginRequestMtu,
  beginScan,
  beginSubscription,
  isBlengTimeout,
  run,
} from '@blengine/tauri/commands'
import type { Failure, ScanFiltersInput } from '@blengine/tauri/commands'
import contract from '../../../../testkits/facade-contract.json'

jest.mock('@tauri-apps/api/core', () => ({ invoke: jest.fn() }))

const { timeoutMs, mtu, waitFailures, cancelOutcomes, pendingWait, afterTerminal, scan } = contract
// Exercise untyped JS callers without widening the TypeScript API.
const nullNumber = null as unknown as number
const invalidTimeouts = [...timeoutMs.invalid, nullNumber, NaN, Infinity, -Infinity]
const ipc = jest.mocked(invoke)
const connection = '17'
const operation = 42
const submit = (value: number) => ['plugin:bleng|begin_request_mtu', { connection, mtu: value }]
const wait = (timeoutMs?: number) => ['plugin:bleng|wait_operation', { operation, timeoutMs }]

beforeEach(() => {
  ipc.mockReset().mockResolvedValueOnce({ operation })
})

it('run validates before pre-abort, leaving the submitted operation untouched', async () => {
  const op = await beginRequestMtu(connection, 247)
  const controller = new AbortController()
  controller.abort()
  for (const ms of invalidTimeouts) {
    await expect(run(op, { timeoutMs: ms, signal: controller.signal })).rejects.toMatchObject(timeoutMs.failure)
  }
  expect(ipc.mock.calls).toEqual([submit(247)])
  ipc.mockResolvedValueOnce(mtu.snapshot)
  await expect(op.wait(10)).resolves.toEqual(mtu.snapshot)
})

it('run releases the signal after a deadline; a later abort cannot cancel the retry', async () => {
  const op = await beginRequestMtu(connection, 247)
  const controller = new AbortController()
  const deadline = waitFailures.find((row) => row.isTimeout)!.failure
  ipc.mockRejectedValueOnce(deadline).mockResolvedValueOnce(mtu.snapshot)
  await expect(run(op, { timeoutMs: 1, signal: controller.signal })).rejects.toMatchObject(deadline)
  const retry = op.wait(10)
  controller.abort()
  await expect(retry).resolves.toEqual(mtu.snapshot)
  expect(ipc.mock.calls).toEqual([submit(247), wait(1), wait(10)])
})

it.each(mtu.valid)('submits MTU %i and returns the negotiated snapshot', async (value) => {
  ipc.mockResolvedValueOnce({ ...mtu.snapshot })
  const op = await beginRequestMtu(connection, value)
  await expect(op.wait()).resolves.toEqual(mtu.snapshot)
  // The host supplies the default when the guest omits the budget.
  expect(DEFAULT_OPERATION_TIMEOUT_MS).toBe(timeoutMs.default)
  expect(ipc.mock.calls).toEqual([submit(value), wait()])
})

it.each([...mtu.invalid, 23.5, NaN, Infinity, -Infinity, nullNumber])('rejects MTU %s before IPC', async (value) => {
  const rejected = beginRequestMtu(connection, value)
  await expect(rejected).rejects.toBeInstanceOf(BlengError)
  await expect(rejected).rejects.toMatchObject(mtu.failure)
  expect(ipc).not.toHaveBeenCalled()
})

it.each(timeoutMs.valid)('forwards %i ms', async (ms) => {
  ipc.mockResolvedValueOnce({ ...mtu.snapshot })
  const op = await beginRequestMtu(connection, 247)
  await expect(op.wait(ms)).resolves.toEqual(mtu.snapshot)
  expect(ipc.mock.calls).toEqual([submit(247), wait(ms)])
})

it.each(invalidTimeouts)('rejects %s ms without consuming the wait', async (ms) => {
  ipc.mockResolvedValueOnce({ ...mtu.snapshot })
  const op = await beginRequestMtu(connection, 247)
  const rejected = op.wait(ms)
  await expect(rejected).rejects.toBeInstanceOf(BlengError)
  await expect(rejected).rejects.toMatchObject({ ...timeoutMs.failure, isTimeout: false })
  expect(ipc.mock.calls).toEqual([submit(247)])
  await expect(op.wait(10)).resolves.toEqual(mtu.snapshot)
  expect(ipc.mock.calls).toEqual([submit(247), wait(10)])
})

it.each(waitFailures)('projects $failure.message', async ({ failure, isTimeout }) => {
  ipc.mockRejectedValueOnce(structuredClone(failure)).mockResolvedValueOnce({ ...mtu.snapshot })
  const op = await beginRequestMtu(connection, 247)
  const error = await op.wait(1).catch((reason: unknown) => reason)
  expect(error).toBeInstanceOf(BlengError)
  expect(error).toMatchObject({ ...failure, isTimeout })
  expect(isBlengTimeout(error)).toBe(isTimeout)
  if (isTimeout) await expect(op.wait(10)).resolves.toEqual(mtu.snapshot)
  expect(ipc.mock.calls).toEqual([submit(247), wait(1), ...(isTimeout ? [wait(10)] : [])])
})

it.each(cancelOutcomes)('returns cancel receipt %s without waiting', async (outcome) => {
  ipc.mockResolvedValueOnce({ outcome })
  const op = await beginRequestMtu(connection, 247)
  await expect(op.cancel()).resolves.toBe(outcome)
  expect(ipc.mock.calls).toEqual([submit(247), ['plugin:bleng|cancel_operation', { operation }]])
})

it.each(pendingWait)('keeps the pending wait independent of $receipt', async ({ receipt, terminalFailure }) => {
  let finish!: () => void
  const terminal = new Promise((resolve, reject) => {
    finish = () => terminalFailure ? reject(terminalFailure) : resolve(mtu.snapshot)
  })
  ipc.mockReturnValueOnce(terminal).mockResolvedValueOnce({ outcome: receipt })
    .mockRejectedValueOnce(afterTerminal.ipc)
  const op = await beginRequestMtu(connection, 247)
  const settled = jest.fn()
  const pending = op.wait(100).finally(settled)
  await expect(op.cancel()).resolves.toBe(receipt)
  expect(settled).not.toHaveBeenCalled()
  finish()
  if (terminalFailure) {
    await expect(pending).rejects.toMatchObject(terminalFailure)
  } else {
    await expect(pending).resolves.toEqual(mtu.snapshot)
  }
  // A spent window id is reported by the host, not cached in the guest.
  await expect(op.wait(200)).rejects.toMatchObject(afterTerminal.ipc)
  expect(ipc.mock.calls).toEqual([
    submit(247), wait(100), ['plugin:bleng|cancel_operation', { operation }], wait(200),
  ])
})

describe('notification batches', () => {
  const spec = contract.notifications
  const { limit, pollMs, payload } = spec
  const where = { connection, session: '29', characteristic: '37' }
  const subscription = '53'
  const ended = { kind: 'ended', connection, session: where.session, subscription, reason: spec.end }
  const value = (bytes: number[]) => ({
    ...where, subscription, kind: 'value', value: btoa(String.fromCharCode(...bytes)),
  })
  const batch = ['plugin:bleng|subscription_next_batch', { subscription, maxValues: limit, timeoutMs: pollMs }]
  const single = ['plugin:bleng|subscription_next', { subscription, timeoutMs: pollMs }]
  const detach = ['plugin:bleng|detach_subscription', { subscription }]
  let lane: Awaited<ReturnType<typeof beginSubscription>>

  beforeEach(async () => {
    ipc.mockResolvedValueOnce({ ...where, subscription, actualMode: 'notification' })
    lane = await beginSubscription(where)
    await lane.waitUntilEnabled()
    ipc.mockClear()
  })

  it.each(spec.bursts)('drains $values values before the end', async ({ values, sizes }) => {
    const expected = Array.from({ length: values }, (_, i) => i)
    const queue = [...expected.map((i) => value([i])), ended]
    const seen = []
    for (const size of sizes) {
      ipc.mockResolvedValueOnce(queue.splice(0, limit))
      const events = await lane.nextEvents(limit, pollMs)
      expect(events).toHaveLength(size)
      for (const event of events) {
        expect(event.subscription).toBe(subscription)
        seen.push(event.kind === 'value' ? event.value[0] : event.reason)
      }
    }
    expect(seen).toEqual([...expected, spec.end])
    expect(ipc.mock.calls).toEqual(sizes.map(() => batch))
  })

  it('allows an explicit retry after a full batch and an idle wait', async () => {
    const head = Array.from({ length: limit }, (_, i) => value([i]))
    ipc.mockResolvedValueOnce(head).mockRejectedValueOnce(spec.idle)
      .mockResolvedValueOnce([value([limit]), ended])
    const events = await lane.nextEvents(limit, pollMs)
    await expect(lane.nextEvents(limit, pollMs)).rejects.toMatchObject({ ...spec.idle, isTimeout: true })
    events.push(...await lane.nextEvents(limit, pollMs))
    expect(events.map((e) => e.kind === 'value' ? e.value[0] : e.reason))
      .toEqual([...Array.from({ length: limit + 1 }, (_, i) => i), spec.end])
    expect(ipc.mock.calls).toEqual([batch, batch, batch])
  })

  it('returns independent bytes, including an empty value, and leaves the IPC tail unread', async () => {
    const repeated = value(payload)
    ipc.mockResolvedValueOnce([repeated, repeated, value([])]).mockResolvedValueOnce(ended)
    const events = await lane.nextEvents(limit, pollMs)
    const bytes = events.flatMap((event) => event.kind === 'value' ? [event.value] : [])
    expect(bytes.map((item) => [...item])).toEqual([payload, payload, []])
    bytes[0].fill(1)
    expect([...bytes[1]]).toEqual(payload)
    await expect(lane.nextEvents(0, pollMs)).rejects.toMatchObject({ code: 'invalid_batch_limit' })
    await expect(lane.nextEvent(pollMs)).resolves.toEqual(ended)
    expect(ipc.mock.calls).toEqual([batch, single])
  })

  it('keeps single and batch pulls on one cursor while the first reply is pending', async () => {
    let finish!: (result: unknown) => void
    ipc.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
      .mockResolvedValueOnce(ended)
    const first = lane.nextEvents(limit, pollMs)
    const other = lane.nextEvent(pollMs)
    finish([value(payload)])
    await expect(other).rejects.toMatchObject(spec.busy)
    await expect(first).resolves.toMatchObject([{ kind: 'value', value: Uint8Array.from(payload) }])
    await expect(lane.nextEvent(pollMs)).resolves.toEqual(ended)
    expect(ipc.mock.calls).toEqual([batch, single])
  })

  it.each(['single', 'batch'])('discards a late %s reply after confirmed detach', async (kind) => {
    let finish!: (result: unknown) => void
    ipc.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
      .mockResolvedValueOnce(undefined).mockResolvedValueOnce({ operation: 91 })
    const pending = kind === 'single' ? lane.nextEvent(pollMs) : lane.nextEvents(limit, pollMs)
    await lane.detach()
    finish(kind === 'single' ? value(payload) : [value(payload), ended])
    await expect(pending).rejects.toMatchObject(spec.detached)
    expect(ipc.mock.calls).toEqual([kind === 'single' ? single : batch, detach])
    await expect(lane.beginDisable()).resolves.toMatchObject({ operation: 91 })
    expect(ipc.mock.calls.at(-1)).toEqual(['plugin:bleng|begin_disable_subscription', { subscription }])
  })

  it('return discards a pending notification without disabling', async () => {
    let finish!: (result: unknown) => void
    ipc.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
    const iterator = lane.events({ timeoutMs: 10 })[Symbol.asyncIterator]()
    const pending = iterator.next()
    const closing = iterator.return!()
    finish(value([1]))
    await expect(pending).resolves.toEqual({ done: true, value: undefined })
    await expect(closing).resolves.toMatchObject({ done: true })
    expect(ipc.mock.calls).toEqual([['plugin:bleng|subscription_next', { subscription, timeoutMs: 10 }], detach])
  })

  it('does not discard a pending value when detach fails', async () => {
    let finish!: (result: unknown) => void
    const failure = new Error('IPC unavailable')
    ipc.mockReturnValueOnce(new Promise((resolve) => { finish = resolve })).mockRejectedValueOnce(failure)
    const pending = lane.nextEvent(pollMs)
    await expect(lane.detach()).rejects.toBe(failure)
    finish(value(payload))
    await expect(pending).resolves.toMatchObject({ kind: 'value', value: Uint8Array.from(payload) })
  })

  it('rejects an empty batch and preserves a host overflow error', async () => {
    ipc.mockResolvedValueOnce([]).mockRejectedValueOnce(spec.overflow.ipc)
    await expect(lane.nextEvents(limit, pollMs)).rejects.toMatchObject(spec.emptyBatch)
    await expect(lane.nextEvents(limit, pollMs)).rejects.toMatchObject(spec.overflow.ipc)
    expect(ipc.mock.calls).toEqual([batch, batch])
  })
})

describe('scan filter integers', () => {
  const manufacturerData = (companyId: number) => ({ companyId, data: 'AQ==', mask: null })
  const android = (reportDelayMs: number | null) => ({ reportDelayMs, scanMode: null, phy: null, legacy: null })

  it.each([
    { field: 'companyId', min: 0, max: 0xffff, filters: (companyId: number) => ({ companyId }) },
    { field: 'manufacturerData.companyId', min: 0, max: 0xffff, filters: (id: number) => ({ manufacturerData: manufacturerData(id) }) },
    { field: 'minRssi', min: -32768, max: 32767, filters: (minRssi: number) => ({ minRssi }) },
    { field: 'android.reportDelayMs', min: 0, max: 0xffffffff, filters: (ms: number) => ({ android: android(ms) }) },
  ])('rejects invalid $field before IPC and forwards both bounds', async ({ field, min, max, filters }) => {
    for (const value of [min - 1, max + 1, 0.5, NaN, Infinity, -Infinity]) {
      const rejected = beginScan({ filters: filters(value) })
      await expect(rejected).rejects.toBeInstanceOf(BlengError)
      await expect(rejected).rejects.toMatchObject({
        domain: 'input', code: 'invalid_scan_options', message: expect.stringContaining(field),
      })
    }
    expect(ipc).not.toHaveBeenCalled()
    ipc.mockResolvedValueOnce({ operation })
    for (const value of [min, max]) {
      await beginScan({ filters: filters(value) })
      expect(ipc).toHaveBeenLastCalledWith('plugin:bleng|begin_scan', { millis: undefined, filters: filters(value) })
    }
  })

  it('preserves nullable filters but requires a companyId inside a manufacturer predicate', async () => {
    for (const companyId of [null, undefined]) {
      const filters = { manufacturerData: { companyId, data: 'AQ==', mask: null } } as unknown as ScanFiltersInput
      await expect(beginScan({ filters })).rejects.toMatchObject({ domain: 'input', code: 'invalid_scan_options' })
    }
    expect(ipc).not.toHaveBeenCalled()
    const filters = { companyId: null, manufacturerData: null, minRssi: null, android: android(null) }
    await beginScan({ filters })
    expect(ipc.mock.calls).toStrictEqual([['plugin:bleng|begin_scan', { millis: undefined, filters }]])
  })
})

describe('scan cursor', () => {
  const session = '81'
  const ended = { kind: 'ended', session, reason: 'requested', error: null }
  const pull = ['plugin:bleng|scan_next', { session, timeoutMs: scan.pollMs }]
  const detach = ['plugin:bleng|detach_scan', { session }]

  async function startedScan() {
    ipc.mockResolvedValueOnce({ session })
    const lane = await beginScan()
    await lane.waitUntilStarted()
    ipc.mockClear()
    return lane
  }

  it.each(['single', 'batch'])('preserves a failed scan terminal on a %s pull', async (kind) => {
    const lane = await startedScan()
    const failure: Failure = {
      domain: 'operation', code: 'ble.backend', message: 'scanner failed',
      platform: { platform: 'android', status: 3, code: '3', name: null, message: null, attCode: null },
    }
    const terminal = { kind: 'ended', session, reason: 'failed', failure, error: failure.message }
    ipc.mockResolvedValueOnce(kind === 'single' ? terminal : [terminal])
    const event = kind === 'single' ? await lane.nextEvent() : (await lane.nextEvents())[0]
    if (event?.kind !== 'ended' || event.reason !== 'failed') throw new Error('missing failed scan end')
    expect(event.failure.platform?.status).toBe(3)
    expect(event).toEqual(terminal)
    expect(lane.isScanning).toBe(false)
  })

  it.each(scan.streams)('iterates $pulls', async ({ pulls, seen, breakEarly, detaches }) => {
    const lane = await startedScan()
    for (const step of pulls) {
      if (step === 'advertisement') {
        ipc.mockResolvedValueOnce({ kind: step, peripheral: '1', services: [], rssi: -42 })
      } else if (step === 'ended') {
        ipc.mockResolvedValueOnce(ended)
      } else if (step === 'idle' || step === 'detached') {
        ipc.mockRejectedValueOnce(scan[step])
      } else {
        throw new Error('Unknown scan step: ' + step)
      }
    }
    const received = []
    for await (const event of lane.events({ timeoutMs: scan.pollMs })) {
      received.push(event.kind === 'ended' ? event.reason : event.kind)
      if (breakEarly) break
    }
    expect(received).toEqual(seen)
    expect(ipc.mock.calls).toEqual([...pulls.map(() => pull), ...Array(detaches).fill(detach)])
    expect(lane.isScanning).toBe(false)
    if (breakEarly) {
      // The guest still routes direct pulls to the original session after detach.
      ipc.mockRejectedValueOnce(scan.detached)
      await expect(lane.nextEvent(scan.pollMs)).rejects.toMatchObject(scan.detached)
      expect(ipc.mock.calls.at(-1)).toEqual(pull)
    }
  })

  const batch = ['plugin:bleng|scan_next_batch', { session, maxItems: scan.batch.limit, timeoutMs: scan.pollMs }]
  const ads = scan.batch.names.map((name) => ({ kind: 'advertisement', name, peripheral: '1', services: [], rssi: -42 }))

  it.each(['return', 'throw'])('%s closes a quiet pending scan without retrying', async (exit) => {
    const lane = await startedScan()
    const events = lane.events({ timeoutMs: 10 })
    await events[Symbol.asyncIterator]().return!()
    const iterator = events[Symbol.asyncIterator]()
    expect(ipc).not.toHaveBeenCalled()

    let expire!: (error: unknown) => void
    ipc.mockReturnValueOnce(new Promise((_, reject) => { expire = reject }))
      .mockImplementationOnce(async (command) => {
        if (command === 'plugin:bleng|scan_next') throw scan.idle
      })
      .mockResolvedValueOnce(ended) // Bound a broken retry loop.
    const pending = iterator.next()
    const error = new Error('consumer stopped')
    const closing = exit === 'throw'
      ? expect(iterator.throw!(error)).rejects.toBe(error)
      : expect(iterator.return!()).resolves.toEqual({ done: true, value: undefined })
    expire(scan.idle)
    await closing
    const results = await Promise.all([pending, iterator.return!(), iterator.next()])
    expect(ipc.mock.calls).toEqual([['plugin:bleng|scan_next', { session, timeoutMs: 10 }], detach])
    expect(results).toEqual(Array(3).fill({ done: true, value: undefined }))
  })

  it('preserves a pending batch across invalid and overlapping single pulls', async () => {
    const lane = await startedScan()
    let finish!: (reply: unknown) => void
    ipc.mockReturnValueOnce(new Promise((resolve) => { finish = resolve })).mockResolvedValueOnce(ended)
    const pending = lane.nextEvents(scan.batch.limit, scan.pollMs)
    await expect(lane.nextEvent(0)).rejects.toMatchObject(timeoutMs.failure)
    await expect(lane.nextEvent(scan.pollMs)).rejects.toMatchObject({ code: scan.busy.code })
    expect(lane.isScanning).toBe(true)
    finish([...ads, ended])
    await expect(pending).resolves.toEqual([...ads, ended])
    expect(lane.isScanning).toBe(false)
    expect(ipc.mock.calls).toEqual([batch])
  })

  it.each(['single', 'batch'])('discards late %s scan replies after detach but retains stop', async (kind) => {
    const lane = await startedScan()
    let finish!: (reply: unknown) => void
    ipc.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
      .mockResolvedValueOnce(undefined).mockResolvedValueOnce({ operation: 91 })
    const pending = kind === 'single' ? lane.nextEvent(scan.pollMs) : lane.nextEvents(scan.batch.limit, scan.pollMs)
    await lane.detach()
    finish(kind === 'single' ? ads[0] : ads)
    await expect(pending).rejects.toMatchObject({ code: scan.detached.code })
    expect(lane.isScanning).toBe(false)
    await expect(lane.beginStop()).resolves.toMatchObject({ operation: 91 })
    expect(ipc.mock.calls).toEqual([kind === 'single' ? pull : batch, detach, ['plugin:bleng|begin_scan_stop', { session }]])
  })

  it('keeps a pending scan on failed detach and rejects an impossible empty batch', async () => {
    const lane = await startedScan()
    let finish!: (reply: unknown) => void
    const failure = new Error('IPC unavailable')
    ipc.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
      .mockRejectedValueOnce(failure).mockResolvedValueOnce([])
    const pending = lane.nextEvent(scan.pollMs)
    await expect(lane.detach()).rejects.toBe(failure)
    finish(ads[0])
    await expect(pending).resolves.toEqual(ads[0])
    expect(lane.isScanning).toBe(true)
    await expect(lane.nextEvents(scan.batch.limit, scan.pollMs)).rejects.toMatchObject(scan.emptyBatch)
    expect(ipc.mock.calls).toEqual([pull, detach, batch])
  })

  it('external return wakes a parked 30s scan pull immediately via detach', async () => {
    const lane = await startedScan()
    let rejectPull!: (error: unknown) => void
    ipc.mockImplementationOnce(() => new Promise((_, reject) => { rejectPull = reject }))
      .mockImplementationOnce(async (command) => {
        if (command === 'plugin:bleng|detach_scan') {
          rejectPull(scan.detached)
        }
      })
    const iterator = lane.events({ timeoutMs: 30_000 })[Symbol.asyncIterator]()
    const pending = iterator.next()
    const startedAt = Date.now()
    const closing = iterator.return!()
    await expect(pending).resolves.toEqual({ done: true, value: undefined })
    await expect(closing).resolves.toEqual({ done: true, value: undefined })
    expect(Date.now() - startedAt).toBeLessThan(200)
    expect(ipc.mock.calls).toEqual([
      ['plugin:bleng|scan_next', { session, timeoutMs: 30_000 }],
      detach,
    ])
  })

  it('does not detach the pending pull when another iterator is refused', async () => {
    const lane = await startedScan()
    let finish!: (value: unknown) => void
    ipc.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
      .mockRejectedValueOnce(scan.busy)
    const first = lane.nextEvent(scan.pollMs)
    const other = lane.events({ timeoutMs: scan.pollMs })[Symbol.asyncIterator]()
    const refused = other.next()
    const closing = other.return!()
    await expect(refused).rejects.toBeInstanceOf(BlengError)
    await expect(refused).rejects.toMatchObject({ code: scan.busy.code })
    await expect(closing).resolves.toMatchObject({ done: true })
    expect(ipc.mock.calls).toEqual([pull])
    finish(ads[0])
    await expect(first).resolves.toEqual(ads[0])
    const retry = lane.events({ timeoutMs: scan.pollMs })[Symbol.asyncIterator]()
    await expect(retry.next()).rejects.toMatchObject(scan.busy)
    expect(ipc.mock.calls).toEqual([pull, pull])
  })
})
