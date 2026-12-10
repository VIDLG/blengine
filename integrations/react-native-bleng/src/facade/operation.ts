import type { BlengCancelOutcome } from '../types/BlengFailure'
import type { BlengOperation } from '../types/BlengOperation'
import type { CancelOutcome } from '../generated/bleng_core'
import { BlengOperationError } from '../operation'
import { resolveTimeoutMs, toCancelOutcome, toFfiFailure } from './errors'

export interface NativeOperationLike<TRaw> {
  wait(timeoutMs: number): Promise<TRaw>
  cancel(): Promise<CancelOutcome>
}

export function wrapOperation<TRaw, TOut = TRaw>(
  operation: NativeOperationLike<TRaw>,
  bridgeMessage: string,
  project: (raw: TRaw) => TOut = (raw) => raw as unknown as TOut,
): BlengOperation<TOut> {
  return new OperationFacade(operation, bridgeMessage, project)
}

class OperationFacade<TRaw, TOut> implements BlengOperation<TOut> {
  constructor(
    private readonly operation: NativeOperationLike<TRaw>,
    private readonly bridgeMessage: string,
    private readonly project: (raw: TRaw) => TOut,
  ) {}

  async wait(timeoutMs?: number): Promise<TOut> {
    const budget = resolveTimeoutMs(timeoutMs)
    try {
      return this.project(await this.operation.wait(budget))
    } catch (error) {
      if (error instanceof BlengOperationError) {
        throw error
      }
      throw new BlengOperationError(toFfiFailure(error, this.bridgeMessage))
    }
  }

  async cancel(): Promise<BlengCancelOutcome> {
    try {
      return toCancelOutcome(await this.operation.cancel())
    } catch (error) {
      if (error instanceof BlengOperationError) {
        throw error
      }
      throw new BlengOperationError(toFfiFailure(error, this.bridgeMessage))
    }
  }
}
