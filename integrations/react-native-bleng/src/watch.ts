/**
 * Callback-style helpers over the package's pull lanes.
 *
 * These are JavaScript sugar, not a second native surface: each helper owns one pull loop, treats
 * `bleng.timeout` as idle, and returns an unsubscribe. A lane still has at most one pending pull,
 * so two consumers of the same stream should share it with `shareLane` instead of racing.
 */

import type { BlengAdapterEvent, BlengAdapterObservation } from './types/BlengAdapterObservation'
import type { BlengCentral } from './types/BlengCentral'
import type { BlengConnection } from './types/BlengConnection'
import type { BlengEnd } from './types/BlengEnd'
import { isBlengTimeout } from './operation'

/** The loop's own idle bound; a timeout is not a terminal and is retried. */
const IDLE_TIMEOUT_MS = 30_000

/** Stops the local loop. It never cancels a native operation. */
export type StopWatching = () => void

/**
 * Delivers every adapter change after the call, as a callback.
 *
 * Seed the UI from `initialize()`; this lane reports changes only. It stops on `ended` or a
 * terminal error (forwarded to `onError`), and the unsubscribe only ends this loop.
 */
export function watchAdapter(
  central: BlengCentral,
  listener: (event: BlengAdapterEvent) => void,
  onError?: (error: unknown) => void,
): StopWatching {
  let lane: BlengAdapterObservation
  try {
    lane = central.beginAdapterObservation()
  } catch (error) {
    try {
      onError?.(error)
    } catch {
      // Isolate callback exceptions.
    }
    return () => {}
  }

  let stopped = false
  void (async () => {
    while (!stopped) {
      let event: BlengAdapterEvent
      try {
        event = await lane.nextEvent(IDLE_TIMEOUT_MS)
      } catch (error) {
        if (stopped) return
        if (isBlengTimeout(error)) continue
        stopped = true
        try {
          onError?.(error)
        } catch {
          // Isolate error-handler exceptions.
        }
        return
      }
      if (stopped) return
      if (event.kind === 'ended') stopped = true
      try {
        listener(event)
      } catch {
        // Isolate subscriber exceptions so the pull loop never triggers an unhandled rejection.
      }
    }
  })()

  return () => {
    if (stopped) return
    stopped = true
    try {
      lane.detach()
    } catch {
      // Detach is best-effort; observation cleanup must not throw to callers.
    }
  }
}

/**
 * Delivers one link's retained end as a callback.
 *
 * The end is retained, so a link that already ended answers on the first pull. A timeout is idle
 * and retried; any non-timeout error stops the loop and is forwarded to `onError`. The unsubscribe
 * only ends this loop.
 */
export function watchEnd(
  connection: BlengConnection,
  listener: (ended: BlengEnd) => void,
  onError?: (error: unknown) => void,
): StopWatching {
  let stopped = false
  void (async () => {
    while (!stopped) {
      let ended: BlengEnd
      try {
        ended = await connection.awaitEnd(IDLE_TIMEOUT_MS)
      } catch (error) {
        if (stopped) return
        if (isBlengTimeout(error)) continue
        stopped = true
        try {
          onError?.(error)
        } catch {
          // Isolate error-handler exceptions.
        }
        return
      }
      if (stopped) return
      stopped = true
      try {
        listener(ended)
      } catch {
        // Isolate subscriber exceptions so the watcher never leaks an unhandled rejection.
      }
    }
  })()
  return () => {
    stopped = true
  }
}
