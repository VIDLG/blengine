import type { BlengCentral } from './types/BlengCentral'
import { createBlengCentral } from './facade/central'

/**
 * The owner constructor for this platform.
 *
 * There is one implementation on every platform (`facade/central.ts`): the ubrn facade over the
 * Rust image, picking `Central.nativeApple` or `Central.nativeAndroid` during `initialize()`.
 */
export { createBlengCentral }

type BlengRuntime = typeof globalThis & {
  __blengCentral?: BlengCentral
}

/**
 * The JS-runtime-scoped central used by `BlengProvider`.
 *
 * The slot lives on `globalThis`, so React Fast Refresh re-evaluates modules without creating a
 * second central or dropping live capabilities. A full reload is a new JS runtime: RN invalidates
 * the old native engine, so the app must reconnect; this helper cannot and must not resurrect it.
 */
export function getBlengCentral(): BlengCentral {
  const runtime = globalThis as BlengRuntime
  const existing = runtime.__blengCentral
  if (existing !== undefined) {
    return existing
  }
  const central = createBlengCentral()
  runtime.__blengCentral = central
  return central
}

/**
 * Closes the runtime-scoped central and clears the slot once it reports closure.
 *
 * This is explicit teardown, not an unmount hook: a provider or screen unmount must not close the
 * engine, or navigation and Fast Refresh would tear down live BLE operations. Calling
 * `central.close()` directly leaves this slot pointing at a closed central, so use this helper for
 * the runtime-scoped central. Rejects with `BlengOperationError` if retirement or cleanup fails.
 */
export async function closeBlengCentral(): Promise<void> {
  const runtime = globalThis as BlengRuntime
  const central = runtime.__blengCentral
  if (central === undefined) {
    return
  }
  try {
    await central.close()
  } finally {
    if (central.isClosed && runtime.__blengCentral === central) {
      delete runtime.__blengCentral
    }
  }
}
