import type { BlengCentral, BlengCloseResult } from '../specs/BlengCentral'
import { createBlengCentral } from './create-central'

/**
 * The owner constructor for this platform.
 *
 * There is one implementation on every platform (`create-central.ts`): the ubrn facade over the
 * Rust image. The platform difference lives in `facade/central.ts`, which picks
 * `Central.nativeApple` or `Central.nativeAndroid`.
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
 * Closes the runtime-scoped central and clears the slot only when it reports closure.
 *
 * This is explicit teardown, not an unmount hook: a provider or screen unmount must not close the
 * engine, or navigation and Fast Refresh would tear down live BLE operations. Calling
 * `central.close()` directly leaves this slot pointing at a closed central, so use this helper for
 * the runtime-scoped central.
 */
export async function closeBlengCentral(): Promise<BlengCloseResult> {
  const runtime = globalThis as BlengRuntime
  const central = runtime.__blengCentral
  if (central === undefined) {
    return { closed: true }
  }
  const result = await central.close()
  if (result.closed && runtime.__blengCentral === central) {
    delete runtime.__blengCentral
  }
  return result
}
