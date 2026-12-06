/**
 * Callback-style helpers over the package's pull lanes.
 *
 * These are JavaScript sugar, not a second native surface: each helper owns one pull loop, treats
 * `bleng.timeout` as idle, and returns an unsubscribe. A lane still has at most one pending pull,
 * so two consumers of the same stream should share it with `shareLane` instead of racing.
 */

import type { BlengAdapterNext } from '../specs/BlengAdapterObservation'
import type { BlengCentral } from '../specs/BlengCentral'
import type { BlengConnection, BlengConnectionNext } from '../specs/BlengConnection'
import { isBlengFailure } from './pending'

/** The loop's own idle bound; a timeout is not a terminal and is retried. */
const IDLE_TIMEOUT_MS = 30_000

/** Stops the local loop. It never cancels a native operation. */
export type StopWatching = () => void

function isIdle(event: unknown): boolean {
  return isBlengFailure(event) && event.failure.code === 'bleng.timeout'
}

/**
 * Delivers every adapter change after the call, as a callback.
 *
 * Seed the UI from `initialize()`; this lane reports changes only. It stops on `ended` or a
 * terminal failure, and the unsubscribe only ends this loop.
 */
export async function watchAdapter(
  central: BlengCentral,
  listener: (event: BlengAdapterNext) => void,
): Promise<StopWatching> {
  const submission = central.beginAdapterObservation()
  if (isBlengFailure(submission)) {
    listener(submission)
    return () => {}
  }
  const lane = submission.adapterObservation
  let stopped = false
  void (async () => {
    while (!stopped) {
      let event: BlengAdapterNext
      try {
        event = await lane.nextEvent(IDLE_TIMEOUT_MS)
      } catch {
        // A rejection here is a bridge fault, not a BLE answer; stop instead of spinning.
        stopped = true
        return
      }
      if (stopped) return
      if (isIdle(event)) continue
      if (isBlengFailure(event) || 'ended' in event) stopped = true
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
 * Delivers one link's end as a callback.
 *
 * The end is retained, so a link that already ended answers on the first pull. A timeout is idle
 * and retried; the unsubscribe only ends this loop.
 */
export async function watchEnd(
  connection: BlengConnection,
  listener: (event: BlengConnectionNext) => void,
): Promise<StopWatching> {
  let stopped = false
  void (async () => {
    while (!stopped) {
      let event: BlengConnectionNext
      try {
        event = await connection.awaitEnd(IDLE_TIMEOUT_MS)
      } catch {
        stopped = true
        return
      }
      if (stopped) return
      if (isIdle(event)) continue
      stopped = true
      try {
        listener(event)
      } catch {
        // Isolate subscriber exceptions so the watcher never leaks an unhandled rejection.
      }
    }
  })()
  return () => {
    stopped = true
  }
}
