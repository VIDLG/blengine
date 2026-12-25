/**
 * One screen's command layer: everything that *does* something, as plain functions.
 *
 * It lives outside the component for two reasons.
 *
 * 1. Capabilities are not render state. The central, the scan lane, the link and the subscription
 *    are retained handles with their own lifetimes; keeping them in this closure means a re-render
 *    cannot drop or duplicate one, and no `useRef` bookkeeping is needed.
 * 2. React Compiler only rewrites components and hooks. Command code that awaits, branches and
 *    recovers belongs in neither: kept as a plain function, the compiler skips it instead of
 *    silently giving up on the component that merely calls it.
 *
 * Every wait has a budget, every failure is read by `code` (never by `message`), and nothing here
 * retries: a retry is the caller's policy, so it stays visible in the screen.
 */
import {
  createBlengCentral,
  isBlengError,
  isBlengTimeout,
} from '@blengine/react-native-bleng'
import type {
  BlengCentral,
  BlengConnection,
  BlengScan,
  BlengScanAdvertisement,
  BlengSubscription,
} from '@blengine/react-native-bleng'

/** One bounded budget for every wait on this screen. */
const TIMEOUT = 5_000
/** Recent sightings, not a device inventory: a scan has no stable device identity to key on. */
const MAX_SIGHTINGS = 20

/** Everything the screen renders. Only facts the engine reported belong here. */
export interface Screen {
  adapter: string
  scanning: boolean
  devices: BlengScanAdvertisement[]
  link: 'none' | 'connecting' | 'connected' | 'ended'
  services: string[]
  value?: string
  values: number
  error?: string
}

export const initial: Screen = {
  adapter: 'starting', scanning: false, devices: [], link: 'none', services: [], values: 0,
}

/** How a controller reports. The caller owns the state primitive; the controller owns no state. */
export type ScreenDispatch = (change: (screen: Screen) => Screen) => void

/** The one place a failure becomes text: `code` for decisions, `message` for people. */
export function describe(cause: unknown): string {
  return isBlengError(cause)
    ? `${cause.code}: ${cause.message}`
    : cause instanceof Error ? cause.message : String(cause)
}

function bytes(value: Uint8Array): string {
  const view = value.subarray(0, Math.min(16, value.byteLength))
  const shown = Array.from(view, byte => byte.toString(16).padStart(2, '0')).join(' ')
  return `${value.byteLength} bytes [${shown}]`
}

export interface ScreenController {
  /** Snapshot the adapter. Cheap: no radio access, no scan. */
  initialize(): Promise<void>
  /** End observation. Not a resource reset, and not a substitute for `disconnect`. */
  close(): Promise<void>
  startScan(): Promise<void>
  stopScan(): Promise<void>
  connect(advertisement: BlengScanAdvertisement): Promise<void>
  discoverAndRead(): Promise<void>
  subscribe(): Promise<void>
  disconnect(): Promise<void>
}

/**
 * Build the command layer for one screen.
 *
 * `dispatch` comes from the component's `useState` setter, which is referentially stable, so this
 * runs once per mounted screen and every handle below lives exactly as long as the screen does.
 */
export function createScreenController(dispatch: ScreenDispatch): ScreenController {
  const patch = (partial: Partial<Screen>): void => {
    dispatch(previous => ({ ...previous, ...partial }))
  }

  let central: BlengCentral | undefined
  let initializing = false
  let scanLane: BlengScan | undefined
  let pendingScan: { lane: BlengScan; start: Promise<boolean> } | undefined
  let scanTeardown: Promise<void> | undefined
  let scanGeneration = 0
  let connection: BlengConnection | undefined
  let connecting = false
  let disconnecting = false
  let connectGeneration = 0
  let subscription: BlengSubscription | undefined
  let subscribing = false
  let subscribeGeneration = 0

  /**
   * A pull loop runs while its lane is still *this* lane.
   *
   * Clearing the handle before a teardown is what ends the loop: a loop parked in `nextEvent` then
   * wakes to an end or a timeout, sees it no longer owns the stream, and stops without reporting
   * the caller's own stop as an error.
   */
  const ownsScan = (lane: BlengScan): boolean => scanLane === lane
  const ownsSubscription = (lane: BlengSubscription): boolean => subscription === lane

  const runScanTeardown = (task: () => Promise<void>): Promise<void> => {
    const safeTask = async (): Promise<void> => {
      try {
        await task()
      } catch {
        // Teardown helpers must never produce unhandled rejections.
      }
    }
    const previous = scanTeardown ?? Promise.resolve()
    const next = previous.then(safeTask, safeTask)
    scanTeardown = next
    void next.finally(() => {
      if (scanTeardown === next) scanTeardown = undefined
    })
    return next
  }

  const safeStopScan = async (lane: BlengScan): Promise<void> => {
    try {
      await lane.beginStop().wait(TIMEOUT)
    } catch {
      // Best-effort teardown during cancel/overflow/close.
    } finally {
      lane.detach()
    }
  }

  const safeDisableSubscription = async (lane: BlengSubscription): Promise<void> => {
    try {
      await lane.beginDisable().wait(TIMEOUT)
    } catch {
      // Best-effort teardown during replace/overflow/close.
    } finally {
      lane.detach()
    }
  }

  const safeDisconnect = async (link: BlengConnection): Promise<void> => {
    try {
      await link.beginDisconnect().wait(TIMEOUT)
    } catch {
      // Best-effort teardown during timeout/unmount/close.
    }
  }

  const retireFailedScanStart = async (lane: BlengScan): Promise<void> => {
    await lane.cancelStart().catch(() => {})
    const started = lane.isScanning
      || (await lane.waitUntilStarted(1_000).then(() => true, () => false))
    if (started) {
      await safeStopScan(lane)
    } else {
      lane.detach()
    }
  }

  const retireSubscription = async (
    lane: BlengSubscription,
    enabled: boolean,
  ): Promise<void> => {
    let needsDisable = enabled
    if (!needsDisable) {
      await lane.cancelEnable().catch(() => {})
      needsDisable = await lane.waitUntilEnabled(1_000).then(() => true, () => false)
    }
    if (needsDisable) {
      await safeDisableSubscription(lane)
    } else {
      lane.detach()
    }
  }

  const pullAdvertisements = async (lane: BlengScan, generation: number): Promise<void> => {
    while (ownsScan(lane)) {
      let next
      try {
        next = await lane.nextEvent(TIMEOUT)
      } catch (error) {
        if (!ownsScan(lane)) return
        if (isBlengTimeout(error)) continue
        scanLane = undefined
        await runScanTeardown(() => safeStopScan(lane))
        if (!closed && scanGeneration === generation) {
          patch({ scanning: false, error: describe(error) })
        }
        return
      }
      // A stop or a restart may have happened while this pull was parked.
      if (!ownsScan(lane)) return
      if (next.kind === 'ended') {
        scanLane = undefined
        const reason = next.ended.reason
        if (reason === 'overflowed') {
          await runScanTeardown(() => safeStopScan(lane))
        } else {
          lane.detach()
        }
        if (!closed && scanGeneration === generation) {
          patch({ scanning: false, error: `scan ended: ${reason}` })
        }
        return
      }
      // Sightings carry no device identity on purpose, so rows are keyed by position, not by peer.
      dispatch(previous => ({
        ...previous,
        devices: [next.advertisement, ...previous.devices].slice(0, MAX_SIGHTINGS),
      }))
    }
  }

  const pullValues = async (lane: BlengSubscription): Promise<void> => {
    while (ownsSubscription(lane)) {
      let next
      try {
        next = await lane.nextEvent(TIMEOUT)
      } catch (error) {
        if (!ownsSubscription(lane)) return
        if (isBlengTimeout(error)) continue
        subscription = undefined
        await retireSubscription(lane, true)
        if (!closed) patch({ error: describe(error) })
        return
      }
      // Disabling or dropping the link may have happened while this pull was parked.
      if (!ownsSubscription(lane)) return
      if (next.kind === 'ended') {
        subscription = undefined
        if (next.ended.reason === 'overflowed') {
          await safeDisableSubscription(lane)
        } else {
          lane.detach()
        }
        return
      }
      dispatch(previous => ({ ...previous, values: previous.values + 1 }))
    }
  }

  let closingPromise: Promise<void> = Promise.resolve()
  let lifecycleEpoch = 0
  let closed = false

  const trackClose = (target: BlengCentral): Promise<void> => {
    const pending = target.close().catch(() => {})
    closingPromise = closingPromise.then(() => pending, () => pending)
    return pending
  }

  const initialize = async (): Promise<void> => {
    if (!closed && (central || initializing)) return
    const myEpoch = ++lifecycleEpoch
    closed = false
    initializing = true
    try {
      await closingPromise
      if (closed || lifecycleEpoch !== myEpoch || central) return
      const created = createBlengCentral()
      central = created
      try {
        const snapshot = await created.initialize()
        if (closed || central !== created || lifecycleEpoch !== myEpoch) {
          if (central === created) central = undefined
          await trackClose(created)
          return
        }
        patch({
          adapter: `${snapshot.state} (scan ${snapshot.scanAuthorization}, `
            + `link ${snapshot.connectionAuthorization})`,
        })
      } catch (error) {
        if (central === created) central = undefined
        await trackClose(created)
        if (!closed && lifecycleEpoch === myEpoch) {
          patch({ adapter: 'failed', error: describe(error) })
        }
      }
    } finally {
      if (lifecycleEpoch === myEpoch) initializing = false
    }
  }

  const close = async (): Promise<void> => {
    lifecycleEpoch += 1
    initializing = false
    scanGeneration += 1
    connectGeneration += 1
    subscribeGeneration += 1
    closed = true
    const created = central
    central = undefined
    const activeScan = scanLane
    const startingScan = pendingScan?.lane
    const activeSub = subscription
    // Ending observation also stops both pull loops and invalidates any cached connection handle.
    scanLane = undefined
    pendingScan = undefined
    connection = undefined
    subscription = undefined
    activeScan?.detach()
    startingScan?.detach()
    activeSub?.detach()
    if (created) {
      await trackClose(created)
    } else {
      await closingPromise
    }
  }

  const startScan = async (): Promise<void> => {
    const current = central
    if (!current || closed || scanLane || pendingScan || scanTeardown) return
    const myGen = ++scanGeneration
    patch({ devices: [], scanning: true, error: undefined })
    let lane: BlengScan
    try {
      lane = current.beginScan({ serviceUuids: [], allowDuplicates: false })
    } catch (error) {
      if (!closed && scanGeneration === myGen) {
        patch({ scanning: false, error: describe(error) })
      }
      return
    }
    let startError: unknown
    // Hold one single `waitUntilStarted` promise so `stopScan()` can await it without colliding
    // on Rust's single-consumer `ResultSlot`.
    const start = lane.waitUntilStarted(TIMEOUT).then(
      () => true,
      (error: unknown) => {
        startError = error
        return false
      },
    )
    const entry = { lane, start }
    pendingScan = entry
    const started = await start
    const stillOwned = pendingScan === entry
    if (stillOwned) pendingScan = undefined
    if (!stillOwned) {
      // `stopScan()` or `close()` already took ownership of retiring `lane`.
      return
    }
    if (!started) {
      await runScanTeardown(() => retireFailedScanStart(lane))
      if (!closed && scanGeneration === myGen) {
        patch({ scanning: false, error: describe(startError) })
      }
      return
    }
    if (closed || central !== current || scanGeneration !== myGen) {
      await runScanTeardown(() => safeStopScan(lane))
      return
    }
    scanLane = lane
    void pullAdvertisements(lane, myGen)
  }

  const stopScan = async (): Promise<void> => {
    const stopGen = ++scanGeneration
    const lane = scanLane
    const starting = pendingScan
    // Retire the handles first: the pull loop stops before the stop's own terminal arrives.
    scanLane = undefined
    pendingScan = undefined
    if (!lane && !starting) {
      if (scanTeardown) {
        await scanTeardown
      }
      if (!closed && scanGeneration === stopGen) patch({ scanning: false })
      return
    }
    await runScanTeardown(async () => {
      if (starting) {
        await starting.lane.cancelStart().catch(() => {})
        const started = await starting.start
        if (started) {
          await safeStopScan(starting.lane)
        } else {
          await retireFailedScanStart(starting.lane)
        }
      }
      if (lane) {
        try {
          await lane.beginStop().wait(TIMEOUT)
        } catch (error) {
          if (!closed && scanGeneration === stopGen) patch({ error: describe(error) })
        } finally {
          lane.detach()
        }
      }
    })
    if (!closed && scanGeneration === stopGen) patch({ scanning: false })
  }

  const connect = async (advertisement: BlengScanAdvertisement): Promise<void> => {
    if (closed || connecting || disconnecting || connection) return
    connecting = true
    const myGen = ++connectGeneration
    patch({ link: 'connecting', services: [], value: undefined, values: 0, error: undefined })
    let operation: ReturnType<BlengScanAdvertisement['peripheral']['beginConnect']> | undefined
    try {
      operation = advertisement.peripheral.beginConnect()
      const linked = await operation.wait(TIMEOUT)
      if (closed || connectGeneration !== myGen) {
        await safeDisconnect(linked)
        return
      }
      connection = linked
      patch({ link: 'connected' })
      // The end is retained, so a caller that starts listening late still learns about it.
      void (async () => {
        const END_BUDGET_MS = 120_000
        let earlyTimeouts = 0
        while (connection === linked) {
          const startedAt = Date.now()
          try {
            const ended = await linked.awaitEnd(END_BUDGET_MS)
            if (connection === linked) {
              connection = undefined
              const activeSub = subscription
              subscription = undefined
              activeSub?.detach()
              if (!closed && !disconnecting) {
                patch({ link: 'ended', services: [], error: `link ended: ${ended.reason}` })
              }
            }
            return
          } catch (error) {
            if (connection !== linked) return
            if (isBlengTimeout(error)) {
              if (Date.now() - startedAt < END_BUDGET_MS / 2) {
                earlyTimeouts += 1
                if (earlyTimeouts < 3) continue
              } else {
                earlyTimeouts = 0
                continue
              }
            }
            if (!closed && !disconnecting) {
              patch({ error: describe(error) })
            }
            return
          }
        }
      })()
    } catch (error) {
      if (operation && isBlengTimeout(error)) {
        await operation.cancel().catch(() => {})
        const late = await operation.wait(1_000).catch(() => undefined)
        if (late) {
          await safeDisconnect(late)
        }
      }
      if (!closed && connectGeneration === myGen) {
        patch({ link: 'none', error: describe(error) })
      }
    } finally {
      connecting = false
    }
  }

  let reading = false
  const discoverAndRead = async (): Promise<void> => {
    const current = connection
    if (!current || closed || disconnecting || reading) return
    reading = true
    try {
      const session = await current.beginDiscoverGatt().wait(TIMEOUT)
      if (closed || connection !== current) return
      const services = session.services
      patch({
        services: services.map(service => `${service.kind} ${service.uuid}`),
        value: undefined,
        error: undefined,
      })
      const characteristic = services
        .flatMap(service => service.characteristics)
        .find(item => item.properties.readable)
      if (!characteristic) {
        patch({ error: 'no readable characteristic on this peer' })
        return
      }
      const value = await characteristic.beginRead().wait(TIMEOUT)
      if (closed || connection !== current) return
      patch({ value: `${characteristic.uuid}: ${bytes(value)}` })
    } catch (error) {
      if (!closed && !disconnecting && connection === current) {
        patch({ error: describe(error) })
      }
    } finally {
      reading = false
    }
  }

  let pendingPreviousSubDisable: Promise<void> | undefined
  const subscribe = async (): Promise<void> => {
    const current = connection
    if (!current || closed || disconnecting || subscribing) return
    subscribing = true
    const myGen = ++subscribeGeneration
    const previousSub = subscription
    subscription = undefined
    let lane: BlengSubscription | undefined
    let prevDisable: Promise<void> | undefined
    try {
      if (previousSub) {
        prevDisable = safeDisableSubscription(previousSub)
        pendingPreviousSubDisable = prevDisable
        await prevDisable
      }
      if (closed || connection !== current || subscribeGeneration !== myGen) return
      const session = await current.beginDiscoverGatt().wait(TIMEOUT)
      if (closed || connection !== current || subscribeGeneration !== myGen) return
      const characteristic = session
        .services
        .flatMap(service => service.characteristics)
        .find(item => item.properties.notifiable || item.properties.indicatable)
      if (!characteristic) {
        patch({ error: 'no notifiable characteristic on this peer' })
        return
      }
      // Ask for exactly what the peer advertises; the platform reports what it selected.
      const mode = characteristic.properties.notifiable
        ? 'requireNotification'
        : 'requireIndication'
      lane = characteristic.beginSubscription(mode)
      await lane.waitUntilEnabled(TIMEOUT)
      if (closed || connection !== current || subscribeGeneration !== myGen) {
        const staleLane = lane
        lane = undefined
        await retireSubscription(staleLane, true)
        return
      }
      subscription = lane
      patch({ values: 0, error: undefined })
      void pullValues(lane)
    } catch (error) {
      if (lane) {
        const failedLane = lane
        lane = undefined
        await retireSubscription(failedLane, false)
      }
      if (!closed && subscribeGeneration === myGen) {
        patch({ error: describe(error) })
      }
    } finally {
      if (pendingPreviousSubDisable === prevDisable) {
        pendingPreviousSubDisable = undefined
      }
      subscribing = false
    }
  }

  const disconnect = async (): Promise<void> => {
    const current = connection
    if (!current || closed || disconnecting) return
    disconnecting = true
    subscribeGeneration += 1
    try {
      if (pendingPreviousSubDisable) {
        await pendingPreviousSubDisable.catch(() => {})
      }
      // Disable first: a subscription outlives the link, so it needs its own terminal.
      let disableError: string | undefined
      const lane = subscription
      if (lane) {
        subscription = undefined
        try {
          await lane.beginDisable().wait(TIMEOUT)
        } catch (error) {
          disableError = describe(error)
          if (!closed) patch({ error: disableError })
        } finally {
          lane.detach()
        }
      }
      if (connection !== current) {
        // The peer already dropped while disabling the subscription; `awaitEnd` cleared `connection`.
        if (!closed) patch({ link: 'none', services: [], values: 0, error: disableError })
        return
      }
      try {
        await current.beginDisconnect().wait(TIMEOUT)
        if (connection === current) connection = undefined
        if (!closed) patch({ link: 'none', services: [], values: 0, error: disableError })
      } catch (error) {
        if (connection !== current) {
          // The link ended concurrently while disconnecting, so it is confirmed gone.
          if (!closed) patch({ link: 'none', services: [], values: 0, error: disableError })
        } else {
          // A failed disconnect means "unknown", not "disconnected": keep the state honest.
          if (!closed) patch({ error: describe(error) })
        }
      }
    } finally {
      disconnecting = false
    }
  }

  return {
    initialize, close, startScan, stopScan, connect, discoverAndRead, subscribe, disconnect,
  }
}
