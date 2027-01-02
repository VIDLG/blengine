// Generated from tools/abi/shared-js.ts by `pixi run just binding::shared-js-update`. Do not edit.
/// <reference lib="esnext.disposable" preserve="true" />
// Private facade logic. Each package supplies its own error type and transport callbacks.
type InputError = new (failure: { domain: 'input'; code: string; message: string }) => Error

export function validateOptionalDuration(
  value: number | undefined,
  field: 'timeout' | 'timeoutMs' | 'millis',
  Failure: InputError,
): number | undefined {
  if (value === undefined) return undefined
  if (!Number.isInteger(value) || value < 1 || value > 86_400_000) {
    throw new Failure({
      domain: 'input',
      code: 'invalid_timeout',
      message: `${field} must be an integer between 1 ms and 24 hours`,
    })
  }
  return value
}

export function validateMtu(mtu: number, Failure: InputError): void {
  if (!Number.isInteger(mtu) || mtu < 23 || mtu > 517) {
    throw new Failure({
      domain: 'input',
      code: 'invalid_mtu',
      message: 'mtu must be an integer between 23 and 517',
    })
  }
}

type PhyMaskLike = { le1m?: unknown; le2m?: unknown; leCoded?: unknown }
type PhyPreferenceLike = { tx?: unknown; rx?: unknown; codedOption?: unknown }

function validatePhyMask(mask: unknown, field: 'tx' | 'rx', Failure: InputError): void {
  if (mask === null || typeof mask !== 'object') {
    throw new Failure({
      domain: 'input',
      code: 'invalid_phy',
      message: `${field} phy mask must enable at least one PHY`,
    })
  }
  const { le1m, le2m, leCoded } = mask as PhyMaskLike
  if (
    typeof le1m !== 'boolean' ||
    typeof le2m !== 'boolean' ||
    typeof leCoded !== 'boolean' ||
    (!le1m && !le2m && !leCoded)
  ) {
    throw new Failure({
      domain: 'input',
      code: 'invalid_phy',
      message: `${field} phy mask must enable at least one PHY`,
    })
  }
}

export function validatePhyPreference(preference: unknown, Failure: InputError): void {
  if (preference === null || typeof preference !== 'object') {
    throw new Failure({
      domain: 'input',
      code: 'invalid_phy',
      message: 'preference must be a valid PhyPreference object',
    })
  }
  const { tx, rx, codedOption } = preference as PhyPreferenceLike
  validatePhyMask(tx, 'tx', Failure)
  validatePhyMask(rx, 'rx', Failure)
  if (codedOption !== 'noPreferred' && codedOption !== 's2' && codedOption !== 's8') {
    throw new Failure({
      domain: 'input',
      code: 'invalid_phy',
      message: 'codedOption must be "noPreferred", "s2", or "s8"',
    })
  }
}

// Check before fixed-width encoding can truncate numbers or JSON can turn them into null.
const scanBounds = {
  companyId: [0, 0xffff],
  'manufacturerData.companyId': [0, 0xffff],
  minRssi: [-32768, 32767],
  'android.reportDelayMs': [0, 0xffffffff],
} as const

export function scanInteger(field: keyof typeof scanBounds, value: number, Failure: InputError): number {
  const [min, max] = scanBounds[field]
  if (!Number.isInteger(value) || value < min || value > max) {
    throw new Failure({
      domain: 'input',
      code: 'invalid_scan_options',
      message: `${field} must be an integer between ${min} and ${max}`,
    })
  }
  return value
}

export function pullEvents<T>(
  nextEvent: () => Promise<T>,
  isTerminal: (event: T) => boolean,
  detach: () => void | Promise<void>,
  isFailure: (error: unknown) => error is { readonly code: string },
  canDetachPending?: () => boolean,
): AsyncIterable<T> {
  return {
    [Symbol.asyncIterator](): AsyncIterableIterator<T> {
      let closing = false
      let waiting = false
      let detachPromise: Promise<void> | null = null
      const detachOnce = (): Promise<void> => {
        if (detachPromise === null) {
          try {
            detachPromise = Promise.resolve(detach())
          } catch (error) {
            detachPromise = Promise.reject(error)
          }
        }
        return detachPromise
      }
      const triggerPendingDetach = (): void => {
        if (waiting && (canDetachPending === undefined || canDetachPending())) {
          void detachOnce().catch(() => undefined)
        }
      }
      const iterator = poll()
      return {
        [Symbol.asyncIterator]() { return this },
        next: () => iterator.next(),
        // Generator control requests queue behind next(), including all its idle retries.
        // Detach immediately when parked on an owned nextEvent() pull so external return()/throw()
        // wakes the blocked native/IPC pull instead of stalling until the idle timeout, while
        // never detaching another consumer's pull when this iterator was refused with pull_busy.
        throw(error) {
          closing = true
          triggerPendingDetach()
          return iterator.throw(error)
        },
        return(value) {
          closing = true
          triggerPendingDetach()
          return iterator.return(value)
        },
      }

      async function* poll() {
        let detachOnExit = true
        try {
          while (!closing) {
            let event: T
            waiting = true
            try {
              event = await nextEvent()
            } catch (error) {
              if (isFailure(error)) {
                if (error.code === 'bleng.timeout') continue
                if (error.code === 'delivery.detached') {
                  detachOnExit = false
                  return
                }
                // A refused pull must not detach the other consumer's pending pull.
                if (error.code === 'delivery.pull_busy') detachOnExit = false
              }
              throw error
            } finally {
              waiting = false
            }
            const ended = isTerminal(event)
            if (ended) detachOnExit = false
            if (closing) return
            yield event
            if (ended) return
          }
        } finally {
          if (detachOnExit) {
            await detachOnce()
          } else if (detachPromise !== null) {
            await detachPromise
          }
        }
      }
    },
  }
}

/**
 * Installs `[Symbol.dispose]` or `[Symbol.asyncDispose]` on a prototype or object instance,
 * falling back to `Symbol.for('Symbol.dispose')` / `Symbol.for('Symbol.asyncDispose')` so both
 * native and TypeScript-downleveled `using` / `await using` work on Hermes and older WebViews
 * without mutating global `Symbol`.
 */
export function attachSymbolDispose<T extends object>(
  target: T,
  mode: 'sync' | 'async',
  method: 'detach' | 'close',
): T {
  const sym =
    mode === 'sync'
      ? (Symbol.dispose ?? Symbol.for('Symbol.dispose'))
      : (Symbol.asyncDispose ?? Symbol.for('Symbol.asyncDispose'))
  if (typeof sym === 'symbol') {
    Object.defineProperty(target, sym, {
      value(this: { detach?: () => void; close?: () => Promise<void> }) {
        return method === 'detach' ? this.detach?.() : this.close?.()
      },
      configurable: true,
      writable: true,
    })
  }
  return target
}
